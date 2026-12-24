//! Decode image streams handed out by WinRT (cover art, notification logos).

use isle_core::image::{Image, SharedImage};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use windows::core::{Error, Interface, Result, RuntimeType};
use windows::Foundation::{AsyncOperationCompletedHandler, IAsyncInfo, IAsyncOperation};
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Storage::Streams::IRandomAccessStreamReference;
use windows::Win32::Foundation::{ERROR_TIMEOUT, E_FAIL};

/// `join` with a time limit: these operations are answered by other apps, which can hang.
pub fn wait<T: RuntimeType + 'static>(op: &IAsyncOperation<T>) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    op.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
        let _ = tx.send(()); // the waiter may have given up
        Ok(())
    }))?;
    if rx.recv_timeout(Duration::from_secs(2)).is_err() {
        let _ = op.cast::<IAsyncInfo>().and_then(|info| info.Cancel());
        return Err(ERROR_TIMEOUT.to_hresult().into());
    }
    op.GetResults()
}

/// Decodes the referenced image and scales it down so its long side is at most `max_px`.
pub fn decode(reference: &IRandomAccessStreamReference, max_px: u32) -> Option<SharedImage> {
    try_decode(reference, max_px).inspect_err(|e| log::debug!("image not decoded: {e}")).ok()
}

/// `decode` for callers that care why it failed.
pub fn try_decode(reference: &IRandomAccessStreamReference, max_px: u32) -> Result<SharedImage> {
    let stream = wait(&reference.OpenReadAsync()?)?;
    let decoder = wait(&BitmapDecoder::CreateAsync(&stream)?)?;
    let (raw_w, raw_h) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
    let (w, h) = fit(raw_w, raw_h, max_px);
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(w)?;
    transform.SetScaledHeight(h)?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    let pixels = wait(&decoder.GetPixelDataTransformedAsync(
        BitmapPixelFormat::Rgba8,
        BitmapAlphaMode::Premultiplied,
        &transform,
        ExifOrientationMode::RespectExifOrientation,
        ColorManagementMode::ColorManageToSRgb,
    )?)?;
    // Scaling happens before the EXIF rotation, so a quarter turn swaps the output's sides.
    let turned = decoder.OrientedPixelWidth()? != raw_w;
    let (w, h) = if turned { (h, w) } else { (w, h) };
    let image = Image::new(w, h, pixels.DetachPixelData()?.to_vec());
    image.map(Arc::new).ok_or_else(|| Error::new(E_FAIL, "pixel buffer does not match its size"))
}

/// Shrinks (never enlarges) so the long side is at most `max`, keeping the shape.
fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    let long = w.max(h).max(1);
    if long <= max {
        return (w, h);
    }
    let scale = |v: u32| ((v as u64 * max as u64 + long as u64 / 2) / long as u64).max(1) as u32;
    (scale(w), scale(h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference};

    fn reference(bytes: &[u8]) -> IRandomAccessStreamReference {
        let stream = InMemoryRandomAccessStream::new().unwrap();
        let writer = DataWriter::CreateDataWriter(&stream).unwrap();
        writer.WriteBytes(bytes).unwrap();
        writer.StoreAsync().unwrap().join().unwrap();
        writer.DetachStream().unwrap(); // or dropping the writer closes the stream
        RandomAccessStreamReference::CreateFromStream(&stream).unwrap().cast().unwrap()
    }

    fn png(name: &str, w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        let path = std::env::temp_dir().join(format!("isle-{}-{name}.png", std::process::id()));
        Image::new(w, h, px.repeat((w * h) as usize)).unwrap().save_png(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        bytes
    }

    #[test]
    fn fit_only_shrinks() {
        assert_eq!(fit(100, 50, 256), (100, 50));
        assert_eq!(fit(4000, 2000, 256), (256, 128));
        assert_eq!(fit(1000, 3000, 256), (85, 256));
        assert_eq!(fit(10000, 1, 256), (256, 1));
    }

    #[test]
    fn huge_covers_are_scaled_down() {
        let img = try_decode(&reference(&png("huge", 4000, 2000, [200, 100, 50, 255])), 256).unwrap();
        assert_eq!((img.width, img.height), (256, 128));
        for (got, want) in img.rgba[..4].iter().zip([200u8, 100, 50, 255]) {
            assert!(got.abs_diff(want) <= 1, "{:?}", &img.rgba[..4]);
        }
    }

    #[test]
    fn transparency_comes_out_premultiplied() {
        let img = try_decode(&reference(&png("alpha", 8, 8, [128, 64, 0, 128])), 256).unwrap();
        assert_eq!((img.width, img.height), (8, 8));
        for (got, want) in img.rgba[..4].iter().zip([128u8, 64, 0, 128]) {
            assert!(got.abs_diff(want) <= 1, "{:?}", &img.rgba[..4]);
        }
    }

    #[test]
    fn bad_streams_give_none() {
        assert!(decode(&reference(b"not an image at all"), 256).is_none());
        assert!(decode(&reference(b""), 256).is_none());
        let whole = png("cut", 64, 64, [1, 2, 3, 255]);
        assert!(decode(&reference(&whole[..20]), 256).is_none());
    }
}
