//! Les captures, les miniatures et les mesures attendent un rappel de la carte.
//! La perte du périphérique ou un rappel manquant doivent aussi finir l'attente.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc::{Receiver, TryRecvError}};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Progress {
    lost: Arc<AtomicBool>,
}

impl Progress {
    pub fn track(device: &wgpu::Device) -> Self {
        let status = Self::default();
        let lost = status.lost.clone();
        device.set_device_lost_callback(move |_, _| lost.store(true, Ordering::Relaxed));
        status
    }

    pub fn check(&self) -> Result<(), &'static str> {
        if self.lost.load(Ordering::Relaxed) {
            return Err("périphérique graphique perdu");
        }
        Ok(())
    }

    /// Avec wgpu-core 0.19.4, `Maintain::Wait` peut considérer la soumission
    /// terminée au délai de cinq secondes de Vulkan. Ici seule la notification
    /// autorise la lecture. Au-delà du délai on abandonne, sans lire le tampon.
    pub fn wait<T>(&self, device: &wgpu::Device, done: &Receiver<T>) -> Result<T, &'static str> {
        // Une première image sur pilote logiciel peut demander plus de 16 s.
        self.until(done, Duration::from_secs(30), || {
            device.poll(wgpu::Maintain::Poll);
        })
    }

    fn until<T>(&self, done: &Receiver<T>, limit: Duration, mut poll: impl FnMut()) -> Result<T, &'static str> {
        self.check()?;
        let start = Instant::now();
        loop {
            poll();
            self.check()?;
            match done.try_recv() {
                Ok(value) => return Ok(value),
                Err(TryRecvError::Disconnected) => return Err("rappel graphique interrompu"),
                Err(TryRecvError::Empty) => {}
            }
            let elapsed = start.elapsed();
            if elapsed >= limit {
                return Err("délai d'attente de la carte graphique dépassé");
            }
            // Ne pas ajouter de délai fixe aux images courtes de `--bench`,
            // ni occuper un cœur entier pendant une capture longue.
            if elapsed < Duration::from_millis(2) {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_micros(100));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_missing_callback_times_out_even_if_the_sender_is_still_alive() {
        let (tx, rx) = channel::<()>();
        let status = Progress::default();
        assert_eq!(status.until(&rx, Duration::ZERO, || {}), Err("délai d'attente de la carte graphique dépassé"));
        drop(tx);
        assert_eq!(status.until(&rx, Duration::MAX, || {}), Err("rappel graphique interrompu"));
    }

    #[test]
    fn device_loss_prevents_readback_and_further_polling() {
        let (tx, rx) = channel();
        let status = Progress::default();
        let lost = || Err("périphérique graphique perdu");
        assert_eq!(status.until(&rx, Duration::ZERO, || {
            tx.send(1).unwrap();
            status.lost.store(true, Ordering::Relaxed);
        }), lost());
        assert_eq!(status.until(&rx, Duration::ZERO, || panic!("carte perdue")), lost());
    }

    #[test]
    fn two_completed_frames_keep_their_order() {
        let (tx, rx) = channel();
        let status = Progress::default();
        let mut calls = 0;
        let first = status.until(&rx, Duration::from_secs(1), || {
            calls += 1;
            if calls == 2 {
                tx.send(1).unwrap();
                tx.send(2).unwrap();
            }
        });
        assert_eq!(first, Ok(1));
        assert_eq!(status.until(&rx, Duration::ZERO, || {}), Ok(2));
    }
}
