//! SDL2 traduit les manettes en boutons Xbox, quelle que soit la marque.
//! winit reste seul responsable de la fenêtre et de la file d'événements.

use super::{Sample, TriggerMode};
use libloading::Library;
use std::ffi::{c_int, c_void};
use std::ptr;
use std::time::{Duration, Instant};

// Une impulsion n'est terminée que lorsque SDL a accepté l'arrêt.
// La durée nulle ne borne pas les moteurs dans SDL2.
#[derive(Default)]
enum Motors {
    #[default]
    Off,
    Active,
    Stopping(Instant),
}

impl Motors {
    fn apply(&mut self, now: Instant, low: u16, high: u16, ms: u32, mut send: impl FnMut(u16, u16, u32) -> bool) {
        if let Self::Stopping(at) = *self {
            if now < at {
                return;
            }
        } else {
            if ms > 0 && (low != 0 || high != 0) && send(low, high, ms) {
                *self = Self::Active;
                return;
            }
            if matches!(self, Self::Off) {
                return;
            }
        }
        // Un effet refusé ne remplace pas forcément celui d'avant.
        *self = if send(0, 0, 0) {
            Self::Off
        } else {
            Self::Stopping(now + Duration::from_millis(100))
        };
    }
}

const GAMECONTROLLER: u32 = 0x2000;
type Handle = *mut c_void;
type State = unsafe extern "C" fn(c_int) -> c_int;
type Rumble = unsafe extern "C" fn(Handle, u16, u16, u32) -> c_int;
type Effect = unsafe extern "C" fn(Handle, *const c_void, c_int) -> c_int;

// Une commande refusée ne prouve pas que le pilote a libéré les gâchettes.
enum Resistance {
    Disabled,
    Active(TriggerMode),
    Releasing(Instant),
}

impl Resistance {
    fn apply(&mut self, mode: TriggerMode, now: Instant, mut send: impl FnMut(TriggerMode) -> bool) {
        match *self {
            Self::Active(current) if mode != current => {
                if send(mode) {
                    *self = Self::Active(mode);
                    return;
                }
                eprintln!("[Manette] Le pilote refuse l'effet des gâchettes.");
                if current == TriggerMode::Off {
                    *self = Self::Disabled;
                    return;
                }
            }
            Self::Releasing(at) if now >= at => {}
            _ => return,
        }
        // Tant que la mise au repos échoue, ne renvoyer que celle-ci, à cadence limitée.
        *self = if send(TriggerMode::Off) {
            Self::Disabled
        } else {
            Self::Releasing(now + Duration::from_millis(500))
        };
    }
}

pub(super) struct Driver {
    device: Handle,
    next_scan: Instant,
    pub name: &'static str,
    resistance: Resistance,
    motors: Motors,
    update: unsafe extern "C" fn(),
    count: unsafe extern "C" fn() -> c_int,
    mapped: State,
    open: unsafe extern "C" fn(c_int) -> Handle,
    attached: unsafe extern "C" fn(Handle) -> c_int,
    close: unsafe extern "C" fn(Handle),
    button: unsafe extern "C" fn(Handle, c_int) -> u8,
    axis: unsafe extern "C" fn(Handle, c_int) -> i16,
    kind: Option<unsafe extern "C" fn(Handle) -> c_int>,
    vendor: Option<unsafe extern "C" fn(Handle) -> u16>,
    rumble: Option<Rumble>,
    effect: Option<Effect>,
    quit: unsafe extern "C" fn(u32),
    _library: Library,
}

fn refresh(
    connected: bool,
    next_scan: &mut Instant,
    now: impl Fn() -> Instant,
    mut update: impl FnMut(),
    scan: impl FnOnce() -> bool,
) -> bool {
    if !connected && now() < *next_scan {
        return false;
    }
    update();
    if connected {
        return true;
    }
    if !scan() {
        // Attendre après un échec, même si le pilote a mis du temps à répondre.
        *next_scan = now() + Duration::from_millis(500);
        return false;
    }
    // SDL remet les gâchettes à zéro à l'ouverture du profil. Relire leur
    // état avant que le jeu ne filtre les appuis déjà tenus.
    update();
    true
}

impl Driver {
    pub(super) fn load() -> Option<Self> {
        // Sous Windows, ne jamais chercher la DLL dans le répertoire du jeu ou le PATH.
        #[cfg(windows)]
        let path = std::env::current_exe().ok()?.with_file_name("SDL2.dll");
        #[cfg(not(windows))]
        let path = "libSDL2-2.0.so.0";
        // ABI SDL2 (SDL_gamecontroller.h). Tous les symboles obligatoires sont
        // résolus avant l'initialisation et la bibliothèque survit à leur dernier appel.
        unsafe {
            #[cfg(windows)]
            let lib: Library = libloading::os::windows::Library::load_with_flags(
                path,
                libloading::os::windows::LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .ok()?
            .into();
            #[cfg(not(windows))]
            let lib = Library::new(path).ok()?;
            let ready = lib.get::<unsafe extern "C" fn()>(b"SDL_SetMainReady").ok()?;
            let init = lib.get::<unsafe extern "C" fn(u32) -> c_int>(b"SDL_InitSubSystem").ok()?;
            let events = lib.get::<State>(b"SDL_GameControllerEventState").ok()?;
            let joysticks = lib.get::<State>(b"SDL_JoystickEventState").ok()?;
            let update = *lib.get(b"SDL_GameControllerUpdate").ok()?;
            let count = *lib.get(b"SDL_NumJoysticks").ok()?;
            let mapped = *lib.get(b"SDL_IsGameController").ok()?;
            let open = *lib.get(b"SDL_GameControllerOpen").ok()?;
            let attached = *lib.get(b"SDL_GameControllerGetAttached").ok()?;
            let close = *lib.get(b"SDL_GameControllerClose").ok()?;
            let button = *lib.get(b"SDL_GameControllerGetButton").ok()?;
            let axis = *lib.get(b"SDL_GameControllerGetAxis").ok()?;
            let quit = *lib.get(b"SDL_QuitSubSystem").ok()?;
            ready();
            if init(GAMECONTROLLER) < 0 {
                return None;
            }
            events(0);
            joysticks(0);
            Some(Self {
                device: ptr::null_mut(),
                next_scan: Instant::now(),
                name: "Manette",
                resistance: Resistance::Disabled,
                motors: Motors::Off,
                update,
                count,
                mapped,
                open,
                attached,
                close,
                button,
                axis,
                quit,
                kind: lib.get(b"SDL_GameControllerGetType").ok().map(|s| *s),
                vendor: lib.get(b"SDL_GameControllerGetVendor").ok().map(|s| *s),
                rumble: lib.get(b"SDL_GameControllerRumble").ok().map(|s| *s),
                effect: lib.get(b"SDL_GameControllerSendEffect").ok().map(|s| *s),
                _library: lib,
            })
        }
    }

    pub(super) fn read(&mut self) -> Option<Sample> {
        // Toutes les lectures s'effectuent sur le fil de la fenêtre, entre
        // l'ouverture et la fermeture de la même manette.
        unsafe {
            let connected = !self.device.is_null();
            let scan = || {
                for i in 0..(self.count)() {
                    if (self.mapped)(i) == 0 {
                        continue;
                    }
                    self.device = (self.open)(i);
                    if !self.device.is_null() {
                        // SDL_CONTROLLER_TYPE_PS5. Steam Input peut présenter une Xbox.
                        let kind = self.kind.map(|f| f(self.device)).unwrap_or_default();
                        if self.effect.is_some() && kind == 7 && self.vendor.is_some_and(|f| f(self.device) == 0x054c) {
                            self.resistance = Resistance::Active(TriggerMode::Off);
                        }
                        self.name = match kind {
                            1 | 2 => "Xbox",
                            3 | 4 => "DualShock",
                            7 => "DualSense",
                            _ => "Manette",
                        };
                        println!("[Manette] {} connectée.", self.name);
                        return true;
                    }
                }
                false
            };
            if !refresh(connected, &mut self.next_scan, Instant::now, || (self.update)(), scan) {
                return None;
            }
            if (self.attached)(self.device) == 0 {
                // Une manette retirée ne peut plus recevoir d'ordre de repos.
                self.close_device();
                return None;
            }
            if matches!(self.motors, Motors::Stopping(_)) {
                self.pulse(0, 0, 0);
            }
            let mut buttons = 0;
            for i in 0..=20 {
                if (self.button)(self.device, i) != 0 {
                    buttons |= 1 << i;
                }
            }
            Some(Sample { buttons, axes: std::array::from_fn(|i| (self.axis)(self.device, i as c_int)) })
        }
    }

    pub(super) fn pulse(&mut self, low: u16, high: u16, ms: u32) {
        if let Some(send) = self.rumble
            && !self.device.is_null()
        {
            self.motors.apply(Instant::now(), low, high, ms, |l, h, duration| {
                unsafe { send(self.device, l, h, duration) == 0 }
            });
        }
    }

    pub(super) fn triggers(&mut self, mode: TriggerMode) {
        if self.device.is_null() || matches!(self.resistance, Resistance::Disabled) {
            return;
        }
        let Some(send) = self.effect else { return };
        self.resistance.apply(mode, Instant::now(), |command| {
            let bytes = command.packet();
            // La taille et les deux décalages sont ceux de DS5EffectsState_t dans testgamecontroller.c.
            unsafe { send(self.device, bytes.as_ptr().cast(), bytes.len() as c_int) == 0 }
        });
    }

    pub(super) fn stop(&mut self) {
        if !matches!(self.motors, Motors::Off) {
            self.pulse(0, 0, 0);
        }
        self.triggers(TriggerMode::Off);
    }

    fn close_device(&mut self) {
        unsafe { (self.close)(self.device) };
        self.device = ptr::null_mut();
        self.resistance = Resistance::Disabled;
        self.motors = Motors::Off;
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        if !self.device.is_null() {
            // Dernière chance, même si le délai de reprise n'est pas écoulé.
            if let Resistance::Releasing(at) = &mut self.resistance {
                *at = Instant::now();
            }
            if let Motors::Stopping(at) = &mut self.motors {
                *at = Instant::now();
            }
            self.stop();
            self.close_device();
        }
        unsafe { (self.quit)(GAMECONTROLLER) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_refreshes_held_triggers_and_only_failed_scans_wait() {
        use std::cell::Cell;
        let now = Cell::new(Instant::now());
        let held = Cell::new(false);
        let mut next = now.get();
        let mut scans = 0;
        let mut read = |connected: bool, found: bool| {
            refresh(connected, &mut next, || now.get(), || held.set(true), || {
                scans += 1;
                assert!(held.replace(false)); // SDL ouvre le profil après le premier relevé
                if !found {
                    now.set(now.get() + Duration::from_secs(1));
                }
                found
            })
        };
        assert!(read(false, true) && held.replace(false));
        assert!(read(true, false) && held.replace(false)); // aucune recherche
        assert!(read(false, true) && held.replace(false)); // relève immédiate
        assert!(!read(false, false)); // retrait sans manette de réserve
        now.set(now.get() + Duration::from_millis(499));
        assert!(!read(false, true) && !held.get());
        now.set(now.get() + Duration::from_millis(1));
        assert!(read(false, true) && held.get());
        assert_eq!(scans, 4);
    }

    #[test]
    fn a_refused_reset_only_retries_release_until_acknowledged() {
        use TriggerMode::*;
        let mut state = Resistance::Active(Off);
        let start = Instant::now();
        let mut sent = Vec::new();
        let mut request = |ms, mode| {
            state.apply(mode, start + Duration::from_millis(ms), |command| {
                sent.push((ms, command));
                matches!(sent.len(), 1 | 5)
            });
        };
        request(0, Ready);
        request(1, Aiming); // refus de la visée et de la remise au repos
        request(2, Off);
        request(501, Ready);
        request(502, Off);
        request(1001, Aiming);
        request(2000, Ready);
        assert!(sent == [(0, Ready), (1, Aiming), (1, Off), (501, Off), (1001, Off)]);
        assert!(matches!(state, Resistance::Disabled));
    }
}

#[cfg(test)]
mod motor_tests {
    use super::*;

    #[test]
    fn zero_duration_never_starts_an_unbounded_rumble() {
        let mut motors = Motors::default();
        let mut sent = Vec::new();
        for (low, high, ms) in [(12, 4, 0), (12, 0, 85), (8, 7, 0), (0, 0, 300)] {
            motors.apply(Instant::now(), low, high, ms, |l, h, duration| {
                sent.push((l, h, duration));
                true
            });
        }
        assert_eq!(sent, [(12, 0, 85), (0, 0, 0)]);
    }

    #[test]
    fn refused_rumble_retries_only_the_stop_until_it_succeeds() {
        let mut motors = Motors::default();
        let now = Instant::now();
        let mut sent = Vec::new();
        for ms in [0, 1, 2, 100, 101, 102, 201, 202] {
            motors.apply(now + Duration::from_millis(ms), 0, 7, 300, |l, h, duration| {
                sent.push((ms, l, h, duration));
                matches!(ms, 0 | 201 | 202)
            });
        }
        assert_eq!(sent, [
            (0, 0, 7, 300), (1, 0, 7, 300), (1, 0, 0, 0), (101, 0, 0, 0),
            (201, 0, 0, 0), (202, 0, 7, 300),
        ]);
    }
}
