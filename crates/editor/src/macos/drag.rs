use gpui::Window;
use image::RgbaImage;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSImage, NSPasteboardWriting,
};
use objc2_foundation::{
    NSArray, NSData, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use std::path::Path;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HyshotDraggingSource"]
    struct HyshotDraggingSource;

    unsafe impl NSObjectProtocol for HyshotDraggingSource {}

    unsafe impl NSDraggingSource for HyshotDraggingSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn dragging_session_mask(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }
);

impl HyshotDraggingSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let alloc = mtm.alloc::<Self>();
        unsafe { objc2::msg_send![alloc, init] }
    }
}

pub fn begin_file_drag(window: &Window, file_path: &Path, preview: Option<&RgbaImage>) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(ns_view) = super::window_ext::ns_view_from(window) else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(event) = app.currentEvent() else {
        return false;
    };

    let ns_path = NSString::from_str(&file_path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&ns_path);
    let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*url);
    let item = NSDraggingItem::initWithPasteboardWriter(mtm.alloc(), writer);

    let ns_image = preview.and_then(|img| {
        let png = hyshot_kernels::codec::encode_png_auto(
            img.as_raw(),
            img.width(),
            img.height(),
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Sub,
        )
        .ok()?;
        let data = NSData::with_bytes(&png);
        NSImage::initWithData(NSImage::alloc(), &data)
    });
    let frame = if let Some(ref img) = ns_image {
        let size = img.size();
        let max_side = 148.0f64;
        let scale = (max_side / size.width.max(size.height).max(1.0)).min(1.0);
        NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(size.width * scale, size.height * scale),
        )
    } else {
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(48.0, 48.0))
    };
    unsafe {
        let contents = ns_image
            .as_deref()
            .map(|img| img as *const NSImage as *const objc2::runtime::AnyObject);
        item.setDraggingFrame_contents(frame, contents.map(|p| &*p));
    }

    let source = HyshotDraggingSource::new(mtm);
    let source_proto: &ProtocolObject<dyn NSDraggingSource> = ProtocolObject::from_ref(&*source);
    let items = NSArray::from_slice(&[&*item]);
    let _session = ns_view.beginDraggingSessionWithItems_event_source(&items, &event, source_proto);
    // Keep source alive for AppKit's unretained delegate reference during drag dispatch.
    std::mem::forget(source);
    true
}
