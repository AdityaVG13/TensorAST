use std::ffi::c_void;
unsafe extern "C" { fn release(pointer: *mut c_void); }
pub unsafe fn dispose(pointer: *mut c_void) {
    if !pointer.is_null() { unsafe { release(pointer); } }
}
