//! 通过 Windows UI Automation 读取任务栏可见按钮的实际屏幕边界。
//!
//! 任务栏按钮不一定都有稳定的 Win32 子窗口，因此不能用 `EnumChildWindows` 完整判断
//! 图标、搜索框和系统按钮的占用区域。UIA 的布局/结构事件用于唤醒任务栏线程；按钮边界
//! 只在被唤醒后同步读取，不建立周期性查询。

use std::{
    marker::PhantomData,
    rc::Rc,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, SAFEARRAY,
            },
            Variant::VARIANT,
        },
        UI::Accessibility::{
            AutomationElementMode_None, CUIAutomation, IUIAutomation, IUIAutomationCacheRequest,
            IUIAutomationCondition, IUIAutomationElement, IUIAutomationEventHandler,
            IUIAutomationEventHandler_Impl, IUIAutomationStructureChangedEventHandler,
            IUIAutomationStructureChangedEventHandler_Impl, StructureChangeType,
            TreeScope_Descendants, TreeScope_Subtree, UIA_BoundingRectanglePropertyId,
            UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_EVENT_ID,
            UIA_IsOffscreenPropertyId, UIA_LayoutInvalidatedEventId, UIA_ProcessIdPropertyId,
        },
    },
    core::{Interface, Ref, implement},
};

use super::{CHANGED, GetCurrentThreadId, READY, notify};

/// 当前任务栏查询线程独占的 COM MTA。
struct ComMta {
    _thread_affinity: PhantomData<Rc<()>>,
}

impl ComMta {
    fn initialize() -> windows::core::Result<Self> {
        // SAFETY: 任务栏管理线程是独立线程，本类型不会离开创建线程。
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self {
            _thread_affinity: PhantomData,
        })
    }
}

impl Drop for ComMta {
    fn drop(&mut self) {
        // SAFETY: initialize 成功后才构造 Self；COM 接口由字段顺序先释放。
        unsafe { CoUninitialize() };
    }
}

/// 可跨布局复用的任务栏 UIA 根元素、条件和缓存请求。
struct TaskbarQuery {
    root: IUIAutomationElement,
    provider_process_id: i32,
    condition: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
}

/// 持有任务栏 UIA 布局/结构事件处理器，销毁时注销。
struct TaskbarEventSubscription {
    automation: IUIAutomation,
    root: IUIAutomationElement,
    layout_handler: IUIAutomationEventHandler,
    structure_handler: IUIAutomationStructureChangedEventHandler,
}

/// UIA 事件只触发任务栏线程重新读取，不在回调内做窗口操作。
#[implement(IUIAutomationEventHandler, IUIAutomationStructureChangedEventHandler)]
struct TaskbarLayoutHandler {
    provider_process_id: i32,
    thread: u32,
}

impl TaskbarLayoutHandler_Impl {
    fn notify_if_taskbar_provider(
        &self,
        sender: Ref<'_, IUIAutomationElement>,
    ) -> windows::core::Result<()> {
        // 删除按钮时发送者可能已经失效。仅排除明确来自其他进程的事件。
        // SAFETY: 只读事件缓存，不跨进程查询已销毁的元素。
        let pid = sender
            .as_ref()
            .and_then(|s| unsafe { s.CachedProcessId().ok() });
        if pid.is_none_or(|id| id == self.provider_process_id) {
            notify(self.thread, CHANGED);
        }
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IUIAutomationEventHandler_Impl for TaskbarLayoutHandler_Impl {
    fn HandleAutomationEvent(
        &self,
        sender: Ref<'_, IUIAutomationElement>,
        _event_id: UIA_EVENT_ID,
    ) -> windows::core::Result<()> {
        self.notify_if_taskbar_provider(sender)
    }
}

#[allow(non_snake_case)]
impl IUIAutomationStructureChangedEventHandler_Impl for TaskbarLayoutHandler_Impl {
    fn HandleStructureChangedEvent(
        &self,
        sender: Ref<'_, IUIAutomationElement>,
        _change_type: StructureChangeType,
        _runtime_id: *const SAFEARRAY,
    ) -> windows::core::Result<()> {
        self.notify_if_taskbar_provider(sender)
    }
}

// 每轮只发布一次。相邻两次测量一致时结束，持续变化则以第 5 次采样为准。
// 等待期间收到新请求，直接丢弃本轮采样。
fn settled_buttons(
    requests: &Receiver<u64>,
    delay: Duration,
    mut measure: impl FnMut() -> Option<Vec<RECT>>,
    mut publish: impl FnMut(u64, Option<Vec<RECT>>) -> bool,
) {
    let mut next = requests.recv().ok();
    'batch: while let Some(mut generation) = next {
        generation = requests.try_iter().last().unwrap_or(generation);
        let mut previous = None;
        for attempt in 0..5 {
            if attempt != 0 {
                match requests.recv_timeout(delay) {
                    Ok(id) => {
                        next = Some(id);
                        continue 'batch;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
            let sample = measure().filter(|rects| !rects.is_empty());
            if sample.is_some() && sample == previous {
                break;
            }
            previous = sample;
        }
        if !publish(generation, previous) {
            break;
        }
        next = requests.recv().ok();
    }
}

// 仅任务栏优先时运行。UIA 可能回调本进程的窗口，窗口线程不能同步等待它。
pub(super) struct Buttons {
    request: Sender<u64>,
    results: Receiver<(u64, Option<Vec<RECT>>)>,
    generation: u64,
    cached: Option<(u64, Vec<RECT>)>,
}

impl Buttons {
    pub fn new(bar: HWND) -> Self {
        let (request, rx) = mpsc::channel();
        let (tx, results) = mpsc::channel();
        let handle = bar.0 as usize;
        // SAFETY: 窗口线程的消息队列已经建立。
        let thread = unsafe { GetCurrentThreadId() };
        std::thread::spawn(move || {
            let bar = HWND(handle as *mut _);
            let _apartment = ComMta::initialize().ok();
            // SAFETY: 仅在工作线程创建与使用 COM 接口。
            let automation = _apartment.as_ref().and_then(|_| unsafe {
                CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                    .ok()
            });
            let mut query = None;
            let mut subscription = None;
            settled_buttons(
                &rx,
                Duration::from_millis(150),
                || {
                    if query.is_none()
                        && let Some(client) = &automation
                    {
                        query = create_query(client, bar).ok();
                        if let Some(q) = &query {
                            subscription = subscribe_taskbar_events(client, q, thread).ok();
                        }
                    }
                    let rects = query.as_ref().and_then(|q| read_button_rects(q).ok());
                    if rects.is_none() {
                        // 重新绑定失效的 UIA 根节点及其事件订阅。
                        subscription = None;
                        query = None;
                    }
                    rects
                },
                |generation, rects| {
                    if tx.send((generation, rects)).is_err() {
                        return false;
                    }
                    notify(thread, READY);
                    true
                },
            );
            drop(subscription);
        });
        Self {
            request,
            results,
            cached: None,
            generation: 0,
        }
    }

    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn read(&mut self, refresh: bool) -> Option<&[RECT]> {
        if refresh {
            self.invalidate();
            let _ = self.request.send(self.generation);
            return None;
        }
        for (id, result) in self.results.try_iter() {
            if id != self.generation {
                continue;
            }
            // 查询失败时保留上次有效边界，首次失败则降级到 Win32。
            let rects =
                result.unwrap_or_else(|| self.cached.take().map(|(_, r)| r).unwrap_or_default());
            self.cached = Some((id, rects));
        }
        self.cached
            .as_ref()
            .filter(|(id, _)| *id == self.generation)
            .map(|(_, r)| r.as_slice())
    }
}

impl Drop for TaskbarEventSubscription {
    fn drop(&mut self) {
        // SAFETY: 在注册线程使用同一个 UIA 客户端和事件处理器注销。
        unsafe {
            let _ = self.automation.RemoveAutomationEventHandler(
                UIA_LayoutInvalidatedEventId,
                &self.root,
                &self.layout_handler,
            );
            let _ = self
                .automation
                .RemoveStructureChangedEventHandler(&self.root, &self.structure_handler);
        }
    }
}

/// 建立只匹配 Explorer 可见按钮的任务栏查询。
fn create_query(automation: &IUIAutomation, taskbar: HWND) -> windows::core::Result<TaskbarQuery> {
    // SAFETY: taskbar 由任务栏管理线程验证；查询跨进程建立，Explorer 正在退出时失败并回退。
    let root = unsafe { automation.ElementFromHandle(taskbar)? };
    // SAFETY: 只读取根元素进程 ID，用于排除其他进程的辅助控件。
    let provider_process_id = unsafe { root.CurrentProcessId()? };
    // SAFETY: 条件和临时 VARIANT 均只在本次调用期间使用。
    let button = unsafe {
        automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0),
        )?
    };
    // SAFETY: 同上，读取 Explorer 进程内的按钮。
    let process = unsafe {
        automation
            .CreatePropertyCondition(UIA_ProcessIdPropertyId, &VARIANT::from(provider_process_id))?
    };
    // SAFETY: 同上，只保留屏幕内可见按钮。
    let visible = unsafe {
        automation.CreatePropertyCondition(UIA_IsOffscreenPropertyId, &VARIANT::from(false))?
    };
    // SAFETY: 三个输入条件在调用期间由局部变量持有。
    let condition = unsafe {
        automation.CreateAndConditionFromNativeArray(&[
            Some(button),
            Some(process),
            Some(visible),
        ])?
    };
    // SAFETY: 缓存请求只读取边界与进程属性，避免为每个元素建立完整引用。
    let cache = unsafe { automation.CreateCacheRequest()? };
    unsafe {
        cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
        // 事件处理器需要缓存进程 ID，避免在回调里再次跨进程读取。
        cache.AddProperty(UIA_ProcessIdPropertyId)?;
        cache.SetAutomationElementMode(AutomationElementMode_None)?;
    }
    Ok(TaskbarQuery {
        root,
        provider_process_id,
        condition,
        cache,
    })
}

/// 订阅任务栏 Provider 的布局失效与结构变化事件；事件只负责唤醒工作线程。
fn subscribe_taskbar_events(
    automation: &IUIAutomation,
    query: &TaskbarQuery,
    thread: u32,
) -> windows::core::Result<TaskbarEventSubscription> {
    let layout_handler: IUIAutomationEventHandler = TaskbarLayoutHandler {
        provider_process_id: query.provider_process_id,
        thread,
    }
    .into();
    let structure_handler = layout_handler.cast::<IUIAutomationStructureChangedEventHandler>()?;
    // SAFETY: 注册与注销都发生在创建 UIA 客户端的任务栏线程；两个处理器在失败路径中显式清理。
    unsafe {
        automation.AddAutomationEventHandler(
            UIA_LayoutInvalidatedEventId,
            &query.root,
            TreeScope_Subtree,
            &query.cache,
            &layout_handler,
        )?;
        if let Err(error) = automation.AddStructureChangedEventHandler(
            &query.root,
            TreeScope_Subtree,
            &query.cache,
            &structure_handler,
        ) {
            let _ = automation.RemoveAutomationEventHandler(
                UIA_LayoutInvalidatedEventId,
                &query.root,
                &layout_handler,
            );
            return Err(error);
        }
    }
    Ok(TaskbarEventSubscription {
        automation: automation.clone(),
        root: query.root.clone(),
        layout_handler: layout_handler.clone(),
        structure_handler: structure_handler.clone(),
    })
}

/// 批量读取可见按钮矩形；单个失效元素跳过，保留其余结果。
fn read_button_rects(query: &TaskbarQuery) -> windows::core::Result<Vec<RECT>> {
    // SAFETY: 查询在任务栏管理线程创建并持有；Explorer 退出时错误上抛，调用方回退。
    let elements = unsafe {
        query
            .root
            .FindAllBuildCache(TreeScope_Descendants, &query.condition, &query.cache)?
    };
    // SAFETY: 只读取本次结果集长度。
    let length = unsafe { elements.Length()? };
    let mut rects = Vec::with_capacity(length.max(0) as usize);
    for index in 0..length {
        // SAFETY: index 落在本次结果集范围内；单个元素失效时跳过。
        let Ok(element) = (unsafe { elements.GetElement(index) }) else {
            continue;
        };
        // SAFETY: 只读取缓存请求声明的边界属性。
        let Ok(rect) = (unsafe { element.CachedBoundingRectangle() }) else {
            continue;
        };
        if rect.right > rect.left && rect.bottom > rect.top {
            rects.push(rect);
        }
    }
    Ok(rects)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_publishes_only_the_settled_bounds() {
        for (sequence, expected) in [([264, 213, 208, 208], 208), ([41, 246, 401, 401], 401)] {
            let (tx, rx) = mpsc::channel();
            tx.send(1).unwrap();
            let mut samples = sequence.into_iter();
            let mut output = Vec::new();
            settled_buttons(
                &rx,
                Duration::ZERO,
                || {
                    Some(vec![RECT {
                        left: samples.next().unwrap(),
                        ..Default::default()
                    }])
                },
                |id, rects| {
                    output.push((id, rects.unwrap()[0].left));
                    false
                },
            );
            assert_eq!(output, [(1, expected)]);
        }
    }

    #[test]
    fn new_request_discards_the_unfinished_animation() {
        let (tx, rx) = mpsc::channel();
        tx.send(1).unwrap();
        let mut samples = [41, 142, 142].into_iter();
        let mut output = Vec::new();
        settled_buttons(
            &rx,
            Duration::ZERO,
            || {
                let left = samples.next().unwrap();
                if left == 41 {
                    tx.send(2).unwrap();
                }
                Some(vec![RECT {
                    left,
                    ..Default::default()
                }])
            },
            |id, rects| {
                output.push((id, rects.unwrap()[0].left));
                false
            },
        );
        assert_eq!(output, [(2, 142)]);
    }

    #[test]
    fn refresh_waits_for_new_geometry_and_preserves_last_good_read_on_failure() {
        let (request, rx) = mpsc::channel();
        let (tx, results) = mpsc::channel();
        let mut buttons = Buttons {
            request,
            results,
            cached: None,
            generation: 0,
        };
        let rect = |left| RECT {
            left,
            right: left + 50,
            top: 0,
            bottom: 60,
        };
        tx.send((0, Some(vec![rect(41)]))).unwrap();
        assert_eq!(buttons.read(false).unwrap()[0].left, 41);
        assert!(buttons.read(true).is_none());
        let stale = rx.try_recv().unwrap();
        buttons.invalidate();
        tx.send((stale, Some(vec![rect(160)]))).unwrap();
        assert!(buttons.read(false).is_none());
        assert!(buttons.read(true).is_none());
        let current = rx.try_recv().unwrap();
        tx.send((current, None)).unwrap();
        assert_eq!(buttons.read(false).unwrap()[0].left, 41);
        tx.send((current, Some(vec![rect(401)]))).unwrap();
        assert_eq!(buttons.read(false).unwrap()[0].left, 401);
    }
}
