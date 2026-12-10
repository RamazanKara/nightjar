//! `nightjar-usb-helper`: the program Nightjar's macOS bundle carries beside Nightjar, which
//! takes a USB device from one of macOS's own drivers as root
//! ([`nightjar_desktop_usb::helper`]). Other systems forward such devices without it.

fn main() {
    #[cfg(target_os = "macos")]
    std::process::exit(nightjar_desktop_usb::helper::main(std::env::args_os().skip(1)));
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("nightjar-usb-helper: only macOS has a use for it");
        std::process::exit(64);
    }
}
