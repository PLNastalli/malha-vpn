//! Interface em C, usada pelo Swift. O cabeçalho é `mobile/ios/Malha/malha.h`.
//!
//! Textos entram e saem em UTF-8 terminado em zero. Os que saem são devolvidos com
//! `malha_free`.

use std::{
    ffi::{CStr, CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    time::Duration,
};

use crate::{Session, qr, scan};

/// # Safety
/// `p` é nulo ou um texto em C válido.
unsafe fn text<'a>(p: *const c_char) -> &'a str {
    if p.is_null() { "" } else { unsafe { CStr::from_ptr(p) }.to_str().unwrap_or_default() }
}

fn give(s: Option<String>) -> *mut c_char {
    s.and_then(|s| CString::new(s).ok()).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// Um pânico não pode atravessar para o Swift.
fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Inicia uma sessão. Em caso de erro devolve nulo e, se `error` não for nulo, o motivo.
///
/// # Safety
/// Os textos são válidos e `error` é nulo ou aponta para um ponteiro gravável.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn malha_start(
    config: *const c_char,
    dir: *const c_char,
    device: *const c_char,
    error: *mut *mut c_char,
) -> *mut Session {
    let (config, dir, device) = unsafe { (text(config), text(dir), text(device)) };
    let r = guard(Err(anyhow::anyhow!("falha interna")), || Session::start(config, Path::new(dir), device));
    match r {
        Ok(s) => Box::into_raw(Box::new(s)),
        Err(e) => {
            if !error.is_null() {
                unsafe { *error = give(Some(format!("{e:#}"))) };
            }
            std::ptr::null_mut()
        }
    }
}

/// Envia um pedido. Devolve nulo, ou o motivo da recusa.
///
/// # Safety
/// `s` veio de `malha_start` e não foi encerrada.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn malha_send(s: *const Session, json: *const c_char) -> *mut c_char {
    let (s, json) = unsafe { (s.as_ref(), text(json)) };
    guard(std::ptr::null_mut(), || give(s.and_then(|s| s.send(json).err()).map(|e| format!("{e:#}"))))
}

/// Próximo acontecimento, ou nulo se `wait_ms` passar.
///
/// # Safety
/// Como em `malha_send`. Pode rodar em outra thread, mas não durante `malha_stop`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn malha_next(s: *const Session, wait_ms: u32) -> *mut c_char {
    let s = unsafe { s.as_ref() };
    guard(std::ptr::null_mut(), || give(s.and_then(|s| s.next(Duration::from_millis(wait_ms.into())))))
}

/// Encerra e libera a sessão. Pode levar alguns segundos.
///
/// # Safety
/// `s` veio de `malha_start`, e ninguém mais a usa.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn malha_stop(s: *mut Session) {
    if !s.is_null() {
        guard((), || drop(unsafe { Box::from_raw(s) }));
    }
}

/// QR Code: linhas de `0` e `1` separadas por quebras de linha.
///
/// # Safety
/// `t` é um texto válido.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn malha_qr(t: *const c_char) -> *mut c_char {
    let t = unsafe { text(t) };
    guard(std::ptr::null_mut(), || give(qr(t).ok().map(|q| q.join("\n"))))
}

/// Convite numa imagem em tons de cinza, ou nulo.
///
/// # Safety
/// `luma` aponta para `len` bytes legíveis.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn malha_scan(w: usize, h: usize, stride: usize, luma: *const u8, len: usize) -> *mut c_char {
    if luma.is_null() {
        return std::ptr::null_mut();
    }
    let img = unsafe { std::slice::from_raw_parts(luma, len) };
    guard(std::ptr::null_mut(), || give(scan(w, h, stride, img)))
}

/// # Safety
/// `s` veio de uma destas funções e ainda não foi liberado.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn malha_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}
