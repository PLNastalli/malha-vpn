//! Limita quanto fica "no ar" para não encher a fila do roteador.
//!
//! O BBR mede bem a velocidade da linha, mas ao procurar mais velocidade enche a fila
//! do gargalo, onde um jogo e um download esperam juntos. Aqui a janela dele ganha um
//! teto: o que a linha entrega no tempo de ida e volta sem fila, mais uma folga curta.
//! O excesso espera na nossa fila (`queue.rs`), que deixa o jogo passar na frente.
//!
//! Se o atraso não cai com o teto, a fila é de outro aparelho da casa. Insistir só
//! entregaria a linha a ele, então o teto sai por um tempo. Ainda assim, uma transferência
//! grande pela Malha cede espaço a um download agressivo que divida a mesma linha.

use std::{
    any::Any,
    sync::Arc,
    time::{Duration, Instant},
};

use noq_proto::{
    RttEstimator,
    congestion::{Bbr3Config, Controller, ControllerFactory, ControllerMetrics},
};

/// Por quanto tempo vale o menor atraso visto, caso o caminho mude.
const MEMORY: Duration = Duration::from_secs(15);
/// Voltas seguidas com o teto e ainda com fila até concluir que ela não é nossa.
const PATIENCE: u32 = 6;
/// Pausa do teto; dobra a cada vez que a fila se mostra alheia.
const TRUCE: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(60)];
const FLOOR: u64 = 8 * 1200;

#[derive(Debug, Default)]
pub struct LowDelay(Arc<Bbr3Config>);

impl ControllerFactory for LowDelay {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(Pace { inner: self.0.clone().build(now, mtu), lid: Lid::new(now) })
    }
}

#[derive(Debug, Clone)]
struct Lid {
    cap: Option<u64>,
    /// Menor atraso do período atual e do anterior.
    base: [Duration; 2],
    base_at: Instant,
    round_at: Instant,
    round_min: Duration,
    bytes: u64,
    acks: u32,
    idle: bool,
    /// Voltas seguidas com fila.
    queued: u32,
    /// Velocidade da linha antes dos cortes, em bytes por segundo.
    peak: f64,
    /// Até quando empurrar o BBR de volta àquela velocidade: sozinho ele leva dezenas
    /// de segundos para desfazer o que os cortes lhe ensinaram.
    push: Option<Instant>,
    fit: u64,
    truce: Option<Instant>,
    rest: Duration,
    /// Quando o teto voltou a valer.
    since: Instant,
    /// Depois de um corte, espera o que já estava no ar sair antes de julgar de novo.
    hold: Instant,
}

impl Lid {
    fn new(now: Instant) -> Self {
        Self {
            cap: None,
            base: [Duration::MAX; 2],
            base_at: now,
            round_at: now,
            round_min: Duration::MAX,
            bytes: 0,
            acks: 0,
            idle: false,
            queued: 0,
            peak: 0.,
            push: None,
            fit: 0,
            truce: None,
            rest: TRUCE[0],
            since: now,
            hold: now,
        }
    }

    fn ack(&mut self, now: Instant, delay: Duration, bytes: u64, app_limited: bool, line: impl FnOnce() -> f64) {
        if now.duration_since(self.base_at) > MEMORY {
            (self.base, self.base_at) = ([Duration::MAX, self.base[0]], now);
        }
        self.base[0] = self.base[0].min(delay);
        // O menor atraso da volta: um pacote lento sozinho é ruído do Wi-Fi, não fila.
        self.round_min = self.round_min.min(delay);
        self.bytes += bytes;
        self.acks += 1;
        self.idle |= app_limited;
        let base = self.base[0].min(self.base[1]);
        let took = now.duration_since(self.round_at);
        if took < base.max(Duration::from_millis(10)) || self.acks < 4 {
            return;
        }
        let slack = (base / 4).clamp(Duration::from_millis(8), Duration::from_millis(25));
        let queue = self.round_min.saturating_sub(base);
        let rate = self.bytes as f64 / took.as_secs_f64();
        let sent = self.bytes;
        // O QUIC se diz ocioso sempre que esvazia o que lhe demos, até na arrancada.
        let idle = self.idle && sent < FLOOR;
        let turns = took.max(self.round_min).as_secs_f64() / self.round_min.as_secs_f64().max(1e-3);
        (self.round_at, self.round_min) = (now, Duration::MAX);
        (self.bytes, self.acks, self.idle) = (0, 0, false);
        if self.push.is_some_and(|t| now >= t) {
            self.push = None;
        }
        if self.truce.is_some_and(|t| now < t) || now < self.hold {
            return;
        }
        if self.truce.take().is_some() {
            self.since = now;
        }
        if now.duration_since(self.since) > TRUCE[0] {
            self.rest = TRUCE[0];
        }
        if queue <= slack {
            self.queued = 0;
            // Sobe aos poucos, para descobrir se a linha ficou mais rápida.
            // Só se o teto está mesmo segurando: senão ele iria longe sem se saber por quê.
            let used = sent as f64 / turns;
            self.cap = self.cap.map(|c| if used > 0.8 * c as f64 { c + c / 8 } else { c });
        } else if !idle {
            self.queued += 1;
            if self.queued == 1 {
                self.peak = line().max(rate);
            }
            // Uma volta só pode ser uma rajada, a não ser que a fila seja grande.
            if self.queued >= 2 || queue > 3 * slack {
                // A volta pode ter pegado a arrancada; a estimativa do BBR é mais firme.
                // Mas às vezes sai alta, e aí vale o medido, só que nunca muito abaixo dela:
                // seria ceder a linha a quem a está enchendo.
                let share = if self.queued <= 2 { 1. } else { 0.6 };
                let rate = rate.max(self.peak * share);
                let fit = (rate * (base + slack).as_secs_f64()) as u64;
                self.cap = Some(self.cap.map_or(fit, |c| c.min(fit)).max(FLOOR));
                self.hold = now + base + queue;
            }
            if self.queued >= PATIENCE {
                (self.cap, self.queued) = (None, 0);
                self.truce = Some(now + self.rest);
                self.push = Some(now + Duration::from_secs(2));
                // Com a fila alheia, a volta demora mais e a janela precisa acompanhar.
                self.fit = (self.peak * (base + queue).as_secs_f64()) as u64;
                self.rest = (self.rest * 2).min(TRUCE[1]);
            }
        }
    }
}

#[derive(Debug)]
struct Pace {
    inner: Box<dyn Controller>,
    lid: Lid,
}

impl Controller for Pace {
    fn on_sent(&mut self, now: Instant, bytes: u64, pn: u64) {
        self.inner.on_sent(now, bytes, pn);
    }

    fn on_packet_sent(&mut self, now: Instant, bytes: u16, pn: u64) {
        self.inner.on_packet_sent(now, bytes, pn);
    }

    fn on_cwnd_limited(&mut self) {
        self.inner.on_cwnd_limited();
    }

    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, pn: u64, app_limited: bool, rtt: &RttEstimator) {
        // A estimativa vem em bits.
        let line = || self.inner.metrics().bandwidth_estimate.unwrap_or(0) as f64 / 8.;
        self.lid.ack(now, now.saturating_duration_since(sent), bytes, app_limited, line);
        self.inner.on_ack(now, sent, bytes, pn, app_limited, rtt);
    }

    fn on_end_acks(&mut self, now: Instant, in_flight: u64, app_limited: bool, largest: Option<u64>) {
        self.inner.on_end_acks(now, in_flight, app_limited, largest);
    }

    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, ecn: bool, lost: u64, pn: u64) {
        self.inner.on_congestion_event(now, sent, persistent, ecn, lost, pn);
    }

    fn on_packet_lost(&mut self, lost: u16, pn: u64, now: Instant) {
        self.inner.on_packet_lost(lost, pn, now);
    }

    fn on_spurious_congestion_event(&mut self) {
        self.inner.on_spurious_congestion_event();
    }

    fn on_mtu_update(&mut self, mtu: u16) {
        self.inner.on_mtu_update(mtu);
    }

    fn on_ack_frequency_update(&mut self, threshold: u64, delay: Duration) {
        self.inner.on_ack_frequency_update(threshold, delay);
    }

    fn window(&self) -> u64 {
        let w = self.inner.window();
        match (self.lid.cap, self.lid.push) {
            (Some(c), _) => w.min(c),
            (None, Some(_)) => w.max(self.lid.fit),
            _ => w,
        }
    }

    fn metrics(&self) -> ControllerMetrics {
        let mut m = self.inner.metrics();
        m.congestion_window = self.window();
        if self.lid.push.is_some() {
            m.pacing_rate = m.pacing_rate.map(|r| r.max(self.lid.peak as u64));
        }
        m
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(Self { inner: self.inner.clone_box(), lid: self.lid.clone() })
    }

    fn initial_window(&self) -> u64 {
        self.inner.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uma linha de `rate` bytes/s e 30 ms, com `other` de fila que não é nossa.
    fn line(lid: &mut Lid, now: &mut Instant, rate: f64, secs: f64, want: u64, other: Duration) -> Duration {
        let end = *now + Duration::from_secs_f64(secs);
        let step = Duration::from_secs_f64(1200. / rate);
        let mut delay = Duration::ZERO;
        while *now < end {
            *now += step;
            let window = lid.cap.unwrap_or(want).min(want) as f64;
            delay = Duration::from_secs_f64((window / rate).max(0.030)) + other;
            lid.ack(*now, delay, 1200, false, || rate);
        }
        delay
    }

    #[test]
    fn our_own_queue_is_drained() {
        let mut now = Instant::now();
        let (mut lid, rate) = (Lid::new(now), 2.5e6);
        // Começa vazia; depois pede quatro vezes o que cabe.
        line(&mut lid, &mut now, rate, 0.2, 60_000, Duration::ZERO);
        let d = line(&mut lid, &mut now, rate, 3., 300_000, Duration::ZERO);
        assert!(d < Duration::from_millis(48), "{d:?}");
        // Sem desperdiçar a linha: a janela não fica abaixo do que ela comporta.
        assert!(lid.cap.unwrap() as f64 >= rate * 0.030, "{:?}", lid.cap);
    }

    #[test]
    fn someone_elses_queue_does_not_starve_us() {
        let mut now = Instant::now();
        let (mut lid, rate) = (Lid::new(now), 2.5e6);
        line(&mut lid, &mut now, rate, 0.2, 60_000, Duration::ZERO);
        let mut free = 0;
        for _ in 0..100 {
            line(&mut lid, &mut now, rate, 0.1, 300_000, Duration::from_millis(80));
            free += lid.cap.is_none() as u32;
        }
        assert!(free > 60, "livre em {free}% do tempo");
    }

    #[test]
    fn a_quiet_connection_is_never_limited() {
        let mut now = Instant::now();
        let mut lid = Lid::new(now);
        for i in 0..2000u64 {
            now += Duration::from_millis(15);
            lid.ack(now, Duration::from_millis(30 + i * 7 % 90), 100, true, || 0.);
        }
        assert_eq!(lid.cap, None);
    }
}
