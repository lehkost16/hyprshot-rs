//! Native Win32 OLE drag-and-drop (`DoDragDrop` + `CF_HDROP`), with clipboard fallback on OLE error.

use gpui::Window;
use image::RgbaImage;
use std::ffi::c_void;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering, fence};
use windows_sys::Win32::Foundation::{
    BOOL, DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
    DV_E_FORMATETC, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, GlobalFree,
    OLE_E_ADVISENOTSUPPORTED, S_FALSE, S_OK,
};
use windows_sys::Win32::System::Com::{
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
};
use windows_sys::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, DoDragDrop, OleInitialize,
    OleUninitialize,
};
use windows_sys::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows_sys::Win32::UI::Shell::SHCreateStdEnumFmtEtc;
use windows_sys::core::{GUID, HRESULT};

const CF_HDROP: u16 = 15;
const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_IDATA_OBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);
const IID_IDROP_SOURCE: GUID = GUID::from_u128(0x00000121_0000_0000_c000_000000000046);

#[inline]
fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP,
        ptd: ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT,
        lindex: -1,
        tymed: TYMED_HGLOBAL as u32,
    }
}

fn matches_hdrop(fmt: &FORMATETC) -> bool {
    fmt.cfFormat == CF_HDROP
        && (fmt.dwAspect & DVASPECT_CONTENT) != 0
        && (fmt.lindex == -1 || fmt.lindex == 0)
        && (fmt.tymed & (TYMED_HGLOBAL as u32)) != 0
}

struct OleInitGuard(bool);

impl OleInitGuard {
    fn init() -> Self {
        let hr = unsafe { OleInitialize(ptr::null()) };
        Self(hr == S_OK || hr == S_FALSE)
    }
}

impl Drop for OleInitGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                OleUninitialize();
            }
        }
    }
}

#[repr(C)]
struct DropSourceVtbl {
    query_interface:
        unsafe extern "system" fn(*mut DropSource, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut DropSource) -> u32,
    release: unsafe extern "system" fn(*mut DropSource) -> u32,
    query_continue_drag:
        unsafe extern "system" fn(*mut DropSource, BOOL, MODIFIERKEYS_FLAGS) -> HRESULT,
    give_feedback: unsafe extern "system" fn(*mut DropSource, DROPEFFECT) -> HRESULT,
}

#[repr(C)]
struct DropSource {
    vtbl: *const DropSourceVtbl,
    refs: AtomicU32,
}

static DROP_SOURCE_VTBL: DropSourceVtbl = DropSourceVtbl {
    query_interface: ds_query_interface,
    add_ref: ds_add_ref,
    release: ds_release,
    query_continue_drag: ds_query_continue_drag,
    give_feedback: ds_give_feedback,
};

unsafe extern "system" fn ds_query_interface(
    this: *mut DropSource,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = ptr::null_mut() };
    if riid.is_null() {
        return E_NOINTERFACE;
    }
    let iid = unsafe { &*riid };
    if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_IDROP_SOURCE) {
        unsafe {
            *ppv = this.cast::<c_void>();
            ds_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn ds_add_ref(this: *mut DropSource) -> u32 {
    unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn ds_release(this: *mut DropSource) -> u32 {
    let prev = unsafe { (*this).refs.fetch_sub(1, Ordering::Release) };
    if prev == 1 {
        fence(Ordering::Acquire);
        unsafe { drop(Box::from_raw(this)) };
    }
    prev - 1
}

unsafe extern "system" fn ds_query_continue_drag(
    _this: *mut DropSource,
    escape_pressed: BOOL,
    key_state: MODIFIERKEYS_FLAGS,
) -> HRESULT {
    if escape_pressed != 0 {
        DRAGDROP_S_CANCEL
    } else if (key_state & MK_LBUTTON) == 0 {
        DRAGDROP_S_DROP
    } else {
        S_OK
    }
}

unsafe extern "system" fn ds_give_feedback(_this: *mut DropSource, _effect: DROPEFFECT) -> HRESULT {
    DRAGDROP_S_USEDEFAULTCURSORS
}

#[repr(C)]
struct DataObjectVtbl {
    query_interface:
        unsafe extern "system" fn(*mut FileDataObject, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut FileDataObject) -> u32,
    release: unsafe extern "system" fn(*mut FileDataObject) -> u32,
    get_data:
        unsafe extern "system" fn(*mut FileDataObject, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    get_data_here:
        unsafe extern "system" fn(*mut FileDataObject, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    query_get_data: unsafe extern "system" fn(*mut FileDataObject, *const FORMATETC) -> HRESULT,
    get_canonical_format_etc:
        unsafe extern "system" fn(*mut FileDataObject, *const FORMATETC, *mut FORMATETC) -> HRESULT,
    set_data: unsafe extern "system" fn(
        *mut FileDataObject,
        *const FORMATETC,
        *const STGMEDIUM,
        BOOL,
    ) -> HRESULT,
    enum_format_etc:
        unsafe extern "system" fn(*mut FileDataObject, u32, *mut *mut c_void) -> HRESULT,
    d_advise: unsafe extern "system" fn(
        *mut FileDataObject,
        *const FORMATETC,
        u32,
        *mut c_void,
        *mut u32,
    ) -> HRESULT,
    d_unadvise: unsafe extern "system" fn(*mut FileDataObject, u32) -> HRESULT,
    enum_d_advise: unsafe extern "system" fn(*mut FileDataObject, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct FileDataObject {
    vtbl: *const DataObjectVtbl,
    refs: AtomicU32,
    payload: Vec<u8>,
}

static DATA_OBJECT_VTBL: DataObjectVtbl = DataObjectVtbl {
    query_interface: do_query_interface,
    add_ref: do_add_ref,
    release: do_release,
    get_data: do_get_data,
    get_data_here: do_get_data_here,
    query_get_data: do_query_get_data,
    get_canonical_format_etc: do_get_canonical_format_etc,
    set_data: do_set_data,
    enum_format_etc: do_enum_format_etc,
    d_advise: do_d_advise,
    d_unadvise: do_d_unadvise,
    enum_d_advise: do_enum_d_advise,
};

unsafe extern "system" fn do_query_interface(
    this: *mut FileDataObject,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = ptr::null_mut() };
    if riid.is_null() {
        return E_NOINTERFACE;
    }
    let iid = unsafe { &*riid };
    if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_IDATA_OBJECT) {
        unsafe {
            *ppv = this.cast::<c_void>();
            do_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn do_add_ref(this: *mut FileDataObject) -> u32 {
    unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn do_release(this: *mut FileDataObject) -> u32 {
    let prev = unsafe { (*this).refs.fetch_sub(1, Ordering::Release) };
    if prev == 1 {
        fence(Ordering::Acquire);
        unsafe { drop(Box::from_raw(this)) };
    }
    prev - 1
}

unsafe extern "system" fn do_get_data(
    this: *mut FileDataObject,
    pformatetc: *const FORMATETC,
    pmedium: *mut STGMEDIUM,
) -> HRESULT {
    if pformatetc.is_null() || pmedium.is_null() {
        return E_INVALIDARG;
    }
    if !matches_hdrop(unsafe { &*pformatetc }) {
        return DV_E_FORMATETC;
    }
    let payload = unsafe { &(*this).payload };
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, payload.len()) };
    if hmem.is_null() {
        return E_OUTOFMEMORY;
    }
    let dst = unsafe { GlobalLock(hmem) } as *mut u8;
    if dst.is_null() {
        unsafe { GlobalFree(hmem) };
        return E_OUTOFMEMORY;
    }
    unsafe {
        ptr::copy_nonoverlapping(payload.as_ptr(), dst, payload.len());
        GlobalUnlock(hmem);
        *pmedium = STGMEDIUM {
            tymed: TYMED_HGLOBAL as u32,
            u: STGMEDIUM_0 { hGlobal: hmem },
            pUnkForRelease: ptr::null_mut(),
        };
    }
    S_OK
}

unsafe extern "system" fn do_get_data_here(
    _this: *mut FileDataObject,
    _pformatetc: *const FORMATETC,
    _pmedium: *mut STGMEDIUM,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn do_query_get_data(
    _this: *mut FileDataObject,
    pformatetc: *const FORMATETC,
) -> HRESULT {
    if pformatetc.is_null() {
        return E_INVALIDARG;
    }
    if matches_hdrop(unsafe { &*pformatetc }) {
        S_OK
    } else {
        DV_E_FORMATETC
    }
}

unsafe extern "system" fn do_get_canonical_format_etc(
    _this: *mut FileDataObject,
    _pformatect_in: *const FORMATETC,
    pformatetc_out: *mut FORMATETC,
) -> HRESULT {
    if !pformatetc_out.is_null() {
        unsafe { (*pformatetc_out).ptd = ptr::null_mut() };
    }
    DATA_S_SAMEFORMATETC
}

unsafe extern "system" fn do_set_data(
    _this: *mut FileDataObject,
    _pformatetc: *const FORMATETC,
    _pmedium: *const STGMEDIUM,
    _f_release: BOOL,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn do_enum_format_etc(
    _this: *mut FileDataObject,
    dw_direction: u32,
    ppenum_format_etc: *mut *mut c_void,
) -> HRESULT {
    if ppenum_format_etc.is_null() {
        return E_POINTER;
    }
    if dw_direction != DATADIR_GET as u32 {
        unsafe { *ppenum_format_etc = ptr::null_mut() };
        return E_NOTIMPL;
    }
    let fmt = hdrop_format();
    unsafe { SHCreateStdEnumFmtEtc(1, &fmt, ppenum_format_etc) }
}

unsafe extern "system" fn do_d_advise(
    _this: *mut FileDataObject,
    _pformatetc: *const FORMATETC,
    _advf: u32,
    _p_adv_sink: *mut c_void,
    _pdw_connection: *mut u32,
) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn do_d_unadvise(
    _this: *mut FileDataObject,
    _dw_connection: u32,
) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn do_enum_d_advise(
    _this: *mut FileDataObject,
    ppenum_advise: *mut *mut c_void,
) -> HRESULT {
    if !ppenum_advise.is_null() {
        unsafe { *ppenum_advise = ptr::null_mut() };
    }
    OLE_E_ADVISENOTSUPPORTED
}

/// Starts a native OLE `CF_HDROP` drag session; falls back to copying `CF_HDROP` if OLE fails.
pub fn begin_file_drag(_window: &Window, file_path: &Path, _preview: Option<&RgbaImage>) -> bool {
    let ole = OleInitGuard::init();
    if !ole.0 {
        return super::clipboard::copy_file_uri_to_clipboard(file_path).is_ok();
    }

    let payload = super::clipboard::encode_dropfiles(file_path);
    let data_obj = Box::into_raw(Box::new(FileDataObject {
        vtbl: &DATA_OBJECT_VTBL,
        refs: AtomicU32::new(1),
        payload,
    }));
    let drop_src = Box::into_raw(Box::new(DropSource {
        vtbl: &DROP_SOURCE_VTBL,
        refs: AtomicU32::new(1),
    }));

    let mut effect: DROPEFFECT = DROPEFFECT_NONE;
    let hr = unsafe {
        DoDragDrop(
            data_obj.cast::<c_void>(),
            drop_src.cast::<c_void>(),
            DROPEFFECT_COPY | DROPEFFECT_LINK,
            &mut effect,
        )
    };
    unsafe {
        do_release(data_obj);
        ds_release(drop_src);
    }

    if hr == DRAGDROP_S_DROP || hr == DRAGDROP_S_CANCEL {
        true
    } else {
        super::clipboard::copy_file_uri_to_clipboard(file_path).is_ok()
    }
}
