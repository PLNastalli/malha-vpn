//! Interface Ethernet por canais: quem hospeda o motor entrega e recebe quadros.
use crate::wake::{Wake, WaitSource};
use anyhow::{Context, Result};
use std::{
    io,
    sync::{
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex, OnceLock,
    },
};

type Slot = Arc<OnceLock<Arc<Wake>>>;

/// Lado do hospedeiro para enviar quadros ao motor.
#[derive(Clone)]
pub struct Injector {
    frames: SyncSender<Vec<u8>>,
    wake: Slot,
}
impl Injector {
    /// Descarta o quadro se a fila estiver cheia, como uma placa de rede.
    pub fn send(&self, frame: Vec<u8>) {
        if self.frames.try_send(frame).is_ok() {
            if let Some(wake) = self.wake.get() {
                wake.notify();
            }
        }
    }
}

type Output = Box<dyn FnMut(&[u8]) + Send>;

/// Interface entregue ao motor em `runtime::Options::interface`. Só serve uma vez.
#[derive(Clone)]
pub struct Interface(Arc<Mutex<Option<Tap>>>);
impl Interface {
    pub fn new(output: impl FnMut(&[u8]) + Send + 'static) -> (Self, Injector) {
        let (tx, frames) = mpsc::sync_channel(1024);
        let wake = Slot::default();
        let tap = Tap { frames, output: Box::new(output), wake: wake.clone() };
        (Self(Arc::new(Mutex::new(Some(tap)))), Injector { frames: tx, wake })
    }
    pub(crate) fn take(&self, wake: Arc<Wake>) -> Result<Tap> {
        let tap = self.0.lock().ok().and_then(|mut slot| slot.take());
        let tap = tap.context("a interface já foi usada")?;
        let _ = tap.wake.set(wake);
        Ok(tap)
    }
}

pub struct Tap {
    frames: Receiver<Vec<u8>>,
    output: Output,
    wake: Slot,
}
impl Tap {
    pub(crate) fn poll_fd(&self) -> Option<WaitSource> {
        None
    }
    pub fn receive(&mut self) -> Result<Vec<u8>> {
        self.frames
            .try_recv()
            .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock).into())
    }
    pub fn send(&mut self, frame: &[u8]) -> Result<()> {
        (self.output)(frame);
        Ok(())
    }
}
