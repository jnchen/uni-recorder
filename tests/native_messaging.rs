//! Native-messaging install locations for the Chromium browsers the recorder supports.

#[test]
fn linux_manifest_dirs_cover_claimed_chromium_browsers() {
    let dirs = uni_recorder::browser::native_manifest_dirs();
    let joined = dirs
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    for needle in [
        "google-chrome/NativeMessagingHosts",
        "chromium/NativeMessagingHosts",
        "microsoft-edge/NativeMessagingHosts",
        "BraveSoftware/Brave-Browser/NativeMessagingHosts",
        "opera/NativeMessagingHosts",
        "vivaldi/NativeMessagingHosts",
    ] {
        assert!(
            joined.contains(needle),
            "missing native-messaging directory {needle} in {joined}"
        );
    }
}
