//! Android push alert JNI entry point, delegating sealed opening to `unimatrix-client`.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

pub use unimatrix_client::alerts::notice;
#[cfg(target_os = "android")]
use unimatrix_client::alerts::open_pushed;

/// Called by the Android side when a push arrives. Returns the notification as
/// JSON, or null when there is nothing to show.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_octagoninteractive_unimatrix_app_Alerts_open<'local>(
    mut env: jni::JNIEnv<'local>,
    _class: jni::objects::JClass<'local>,
    data_dir: jni::objects::JString<'local>,
    sealed: jni::objects::JString<'local>,
) -> jni::sys::jstring {
    use std::path::Path;
    let mut text = |value: &jni::objects::JString<'local>| env.get_string(value).ok().map(String::from);
    let (Some(data_dir), Some(sealed)) = (text(&data_dir), text(&sealed)) else {
        return std::ptr::null_mut();
    };
    let secrets = unimatrix_client::secrets::SecretStore::new("UniMatrix App", Some("UNIMATRIX_APP_DATA"));
    let key = |dir: &Path| secrets.read(dir, unimatrix_client::secrets::SEALING_KEY).ok().flatten();
    let Some(notice) = open_pushed(Path::new(&data_dir), &sealed, key) else {
        return std::ptr::null_mut();
    };
    let json = serde_json::to_string(&notice).expect("a notice serialises");
    env.new_string(json).map(|value| value.into_raw()).unwrap_or(std::ptr::null_mut())
}
