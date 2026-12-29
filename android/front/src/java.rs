//! What the launcher asks of the app, over JNI: one static method of `LauncherHost.kt`,
//! `call(what, args)`, which answers `+` and the answer, or `-` and why it could not.

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use sb4_launcher::host::Calls;

const CLASS: &str = "jr/brian/faceship/host/LauncherHost";
const METHOD: &str = "call";
const SIGNATURE: &str = "(Ljava/lang/String;[Ljava/lang/String;)Ljava/lang/String;";

/// The app's side of the launcher.
pub struct App {
    vm: JavaVM,
    class: GlobalRef,
}

impl App {
    /// The app this thread belongs to: the one SDL calls `SDL_main` on, as only a thread of Java's
    /// own finds the app's classes by name.
    pub fn here() -> Result<App, String> {
        // SAFETY: this thread's own, attached for as long as it runs.
        let mut env = unsafe { JNIEnv::from_raw(sb4_sdl::android::java_env()?.cast()) }.map_err(|e| e.to_string())?;
        let found = env.find_class(CLASS).and_then(|class| env.new_global_ref(class)).and_then(|class| Ok(App { vm: env.get_java_vm()?, class }));
        found.map_err(|e| failure(&mut env, &e))
    }
}

/// What went wrong, with the exception that may be behind it written to the system's log and gone:
/// no other call can be made while there is one.
fn failure(env: &mut JNIEnv, error: &jni::errors::Error) -> String {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    format!("the app did not answer: {error}")
}

impl Calls for App {
    fn call(&self, what: &str, args: &[&str]) -> Result<String, String> {
        // (A thread that is attached already stays so.)
        let mut env = self.vm.attach_current_thread().map_err(|e| e.to_string())?;
        // The launcher's own thread never goes back into Java, which is when what is made here
        // would be let go of: so it is at the end of each call.
        let room = i32::try_from(args.len()).unwrap_or(i32::MAX).saturating_add(8);
        let answer = env.with_local_frame(room, |env| -> jni::errors::Result<String> {
            let texts = env.new_object_array(args.len() as i32, "java/lang/String", JObject::null())?;
            for (i, arg) in args.iter().enumerate() {
                let text = env.new_string(arg)?;
                env.set_object_array_element(&texts, i as i32, text)?;
            }
            let what = env.new_string(what)?;
            let class: &JClass = self.class.as_obj().into();
            let answer = env.call_static_method(class, METHOD, SIGNATURE, &[JValue::Object(&what), JValue::Object(&texts)])?.l()?;
            let answer = JString::from(answer);
            Ok(env.get_string(&answer)?.into())
        });
        let answer = answer.map_err(|e| failure(&mut env, &e))?;
        match answer.split_at_checked(1) {
            Some(("+", answer)) => Ok(answer.to_string()),
            Some(("-", why)) => Err(why.to_string()),
            _ => Err(format!("the app's answer was not understood ({answer})")),
        }
    }
}
