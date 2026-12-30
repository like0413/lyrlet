use super::*;
use std::time::Duration;
#[test]
fn reads_thumbnail_across_multiple_chunks() -> Result<()> {
    use windows::{
        Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference},
        core::Interface,
    };
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = (|| {
        let bytes: Vec<u8> = (0..300_003).map(|i| (i % 251) as u8).collect();
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&bytes)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;
        let reference = RandomAccessStreamReference::CreateFromStream(&stream)?;
        assert_eq!(read_bytes(reference.cast()?)?, bytes);
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(include_bytes!("../../assets/tray.png"))?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;
        let reference = RandomAccessStreamReference::CreateFromStream(&stream)?.cast()?;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut worker = Worker::new(tx);
        let job = worker.submit(&reference, None).unwrap();
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(Event::Artwork)
        ));
        assert!(matches!(worker.take(),Some((id,Some(Image::New(..)))) if id==job));
        Ok(())
    })();
    unsafe {
        RoUninitialize();
    }
    result
}
