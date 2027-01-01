//! Windows fixed file version shared by RTSS and AMF diagnostics.

pub(super) fn read(exe: &std::path::Path) -> Option<[u16; 4]> {
    use windows::{
        Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
        },
        core::{HSTRING, w},
    };
    let path = HSTRING::from(exe.as_os_str());
    // SAFETY: `data` has the size Windows reported, VerQueryValueW returns a pointer into it
    // with the length checked here, and the structure is read unaligned before `data` drops.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            None
        } else {
            let mut data = vec![0u8; size as usize];
            if GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).is_err() {
                None
            } else {
                let mut info = std::ptr::null_mut();
                let mut length = 0;
                if !VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut info, &mut length).as_bool()
                    || info.is_null()
                    || (length as usize) < size_of::<VS_FIXEDFILEINFO>()
                {
                    None
                } else {
                    let info = std::ptr::read_unaligned(info.cast::<VS_FIXEDFILEINFO>());
                    Some([
                        (info.dwFileVersionMS >> 16) as u16,
                        info.dwFileVersionMS as u16,
                        (info.dwFileVersionLS >> 16) as u16,
                        info.dwFileVersionLS as u16,
                    ])
                }
            }
        }
    }
}
