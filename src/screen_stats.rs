// Window capture and OCR calls adapted from the MIT-licensed Azeroth Survivors Trainer.
use image::{RgbaImage, imageops::FilterType};
use std::{io, ptr::null_mut, slice, time::Instant};

use crate::diagnostic_log::event;
use windows::{
    Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrResult},
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, SelectObject,
    },
    Storage::Xps::PrintWindow,
    UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible,
    },
};

struct Frame {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
}

struct Apartment;

impl Apartment {
    fn enter() -> windows::core::Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub fn read(pid: u32) -> io::Result<String> {
    let started = Instant::now();

    event("ocr.stage", format_args!("stage=capture_start pid={pid}"));
    let frame = capture(pid)
        .map_err(|e| io::Error::other(format!("CAPTURE FAILED: {e}")))?;

    let captured = started.elapsed();
    event(
        "ocr.stage",
        format_args!(
            "stage=capture_ok pid={pid} width={} height={} elapsed_ms={}",
            frame.width, frame.height, captured.as_millis()
        ),
    );

    event("ocr.stage", format_args!("stage=winrt_init_start pid={pid}"));
    let _apartment = Apartment::enter()
        .map_err(|e| io::Error::other(format!("OCR WINRT INIT FAILED: {e}")))?;
    event("ocr.stage", format_args!("stage=winrt_init_ok pid={pid}"));

    event("ocr.stage", format_args!("stage=engine_create_start pid={pid}"));
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|e| io::Error::other(format!("OCR ENGINE CREATE FAILED: {e}")))?;
    event("ocr.stage", format_args!("stage=engine_create_ok pid={pid}"));

    let image = RgbaImage::from_raw(frame.width as u32, frame.height as u32, frame.pixels)
        .ok_or_else(|| io::Error::other("IMAGE CREATION FAILED: invalid capture dimensions"))?;

    let (width, height) = image.dimensions();
    let limit = OcrEngine::MaxImageDimension()
        .map_err(|e| io::Error::other(format!("OCR MAX IMAGE DIMENSION FAILED: {e}")))?;

    if width.max(height) > limit {
        return Err(io::Error::other(format!(
            "OCR IMAGE TOO LARGE: image={}x{}, Windows OCR limit={limit}",
            width, height
        )));
    }

    let scale = (limit / width.max(height)).clamp(1, 3);
    let scanned = if scale > 1 {
        image::imageops::resize(&image, width * scale, height * scale, FilterType::Lanczos3)
    } else {
        image
    };

    event(
        "ocr.stage",
        format_args!(
            "stage=recognize_start pid={pid} width={} height={} scale={scale}",
