//! Ponte com `com.malha.vpn.Core`, em Kotlin.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    ptr::null_mut,
    time::Duration,
};

use jni::{
    JNIEnv,
    objects::{JByteBuffer, JClass, JObject, JString},
    sys::{jint, jlong, jstring},
};

use crate::{Session, qr, scan};

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn give(env: &JNIEnv, s: Option<String>) -> jstring {
    s.and_then(|s| env.new_string(s).ok()).map_or(null_mut(), |s| s.into_raw())
}

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Sem isto o iroh não descobre os servidores DNS do aparelho.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_malha_vpn_Core_init(env: JNIEnv, _: JClass, context: JObject) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let (Ok(vm), Ok(context)) = (env.get_java_vm(), env.new_global_ref(context)) else { return };
        // SAFETY: os dois ponteiros valem até o processo terminar; a referência global
        // é esquecida de propósito.
        unsafe {
            iroh::dns::install_android_jni_context(
                vm.get_java_vm_pointer().cast(),
                context.as_obj().as_raw().cast(),
            );
        }
        std::mem::forget(context);
    });
}

/// Devolve a sessão, ou lança `IllegalStateException`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_malha_vpn_Core_start(
    mut env: JNIEnv, _: JClass, config: JString, dir: JString, device: JString,
) -> jlong {
    let (config, dir, device) = (text(&mut env, &config), text(&mut env, &dir), text(&mut env, &device));
    let r = guard(Err(anyhow::anyhow!("falha interna")), || Session::start(&config, Path::new(&dir), &device));
    match r {
        Ok(s) => Box::into_raw(Box::new(s)) as jlong,
        Err(e) => {
            let _ = env.throw_new("java/lang/IllegalStateException", format!("{e:#}"));
            0
        }
    }
}

/// # Safety
/// O Kotlin só entrega valores devolvidos por `start` e ainda não encerrados.
unsafe fn session<'a>(s: jlong) -> Option<&'a Session> {
    unsafe { (s as *const Session).as_ref() }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_malha_vpn_Core_send(mut env: JNIEnv, _: JClass, s: jlong, json: JString) -> jstring {
    let json = text(&mut env, &json);
    let e = guard(None, || unsafe { session(s) }.and_then(|s| s.send(&json).err()).map(|e| format!("{e:#}")));
    give(&env, e)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_malha_vpn_Core_next(env: JNIEnv, _: JClass, s: jlong, wait: jint) -> jstring {
    let wait = Duration::from_millis(wait.max(0) as u64);
    let e = guard(None, || unsafe { session(s) }.and_then(|s| s.next(wait)));
    give(&env, e)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_malha_vpn_Core_stop(_: JNIEnv, _: JClass, s: jlong) {
    if s != 0 {
        guard((), || drop(unsafe { Box::from_raw(s as *mut Session) }));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_malha_vpn_Core_qr(mut env: JNIEnv, _: JClass, t: JString) -> jstring {
    let t = text(&mut env, &t);
    give(&env, guard(None, || qr(&t).ok().map(|q| q.join("\n"))))
}

/// `luma` é o plano Y da câmera, num `ByteBuffer` direto.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_malha_vpn_Core_scan(
    env: JNIEnv, _: JClass, w: jint, h: jint, stride: jint, luma: JByteBuffer,
) -> jstring {
    let (Ok(p), Ok(len)) = (env.get_direct_buffer_address(&luma), env.get_direct_buffer_capacity(&luma))
    else { return null_mut() };
    if p.is_null() || w <= 0 || h <= 0 || stride <= 0 {
        return null_mut();
    }
    // SAFETY: a JVM garante endereço e capacidade enquanto `luma` existir.
    let img = unsafe { std::slice::from_raw_parts(p, len) };
    give(&env, guard(None, || scan(w as usize, h as usize, stride as usize, img)))
}
