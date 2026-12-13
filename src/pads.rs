//! Player 2's controller, from every source VIper can see.
//!
//! The game reads its pads through GameInput, one Xbox-style *user* at a time: each of its four
//! pad devices belongs to a user (0 = player 1) and merges every controller paired with that user
//! (`Pad_Update`, game RVA `0x007A_4150`: it asks GameInput for each paired device's reading). A
//! DualSense never shows up on XInput, so reading only XInput (as Couch Co-op did up to 0.1.6) left
//! Player 2 without a pad whenever the two controllers were of different kinds.
//!
//! Sources, each read on its own:
//! * **GameInput devices**: every gamepad GameInput has given a reading for (found by walking the
//!   newest readings and asking each one for its device). Read through the game's own GameInput
//!   object, the way the game reads them. Covers Xbox pads, a DualSense the runtime presents as a
//!   pad, and anything else the game itself can see.
//! * **Game users 2 to 4**: the game's own pad devices of users 1..3, when the runtime pairs a
//!   second controller with a second user.
//! * **XInput slots 1 to 4**: Xbox pads and pads a tool presents as Xbox pads.
//!
//! Which device is player 1's: the GameInput devices paired with user 0 (read from the game's user
//! table), the game's user-0 pad device itself, and, where the table can't be read, a device whose
//! presses show up on the user-0 pad device at the same time.

#![cfg_attr(not(all(target_os = "windows", target_arch = "x86_64")), allow(dead_code))]

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use viper_rt::pad::GameInputGamepad;
use viper_rt::win32::XInputGamepad;

/// Most GameInput devices kept (each holds one reference).
pub const MAX_GI_DEVICES: usize = 8;

/// Where a pad reading comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// XInput user index 0..=3.
    XInput(u8),
    /// Index into the GameInput devices found so far (discovery order).
    GameInput(u8),
    /// The game's own pad device for user 1..=3 (user 0 is player 1).
    GameUser(u8),
}

/// What is known about whose a device is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Player1,
    NotPlayer1,
    Unknown,
}

/// The make of a GameInput device, from its vendor id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Make {
    Xbox,
    PlayStation,
    Other,
    Unknown,
}

impl Make {
    pub fn from_vendor(vendor: u16) -> Self {
        match vendor {
            0x045E => Make::Xbox,
            0x054C => Make::PlayStation,
            0 => Make::Unknown,
            _ => Make::Other,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Make::Xbox => "Xbox",
            Make::PlayStation => "PlayStation",
            Make::Other => "pad",
            Make::Unknown => "GameInput",
        }
    }
}

impl Source {
    pub fn label(self, make: Option<Make>) -> String {
        match self {
            Source::XInput(i) => format!("XInput controller {}", i + 1),
            Source::GameInput(i) => match make {
                Some(m) => format!("Controller #{} ({})", i + 1, m.label()),
                None => format!("Controller #{}", i + 1),
            },
            Source::GameUser(u) => format!("Game player {} pad", u + 1),
        }
    }
}

/// One candidate for Player 2, as the last scan found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cand {
    pub source: Source,
    pub connected: bool,
    pub owner: Owner,
    /// When the pad last showed input (a button, a trigger, a stick past half way); 0: never.
    pub active_ms: u64,
}

/// Auto mode: Player 2's device.
///
/// * **Single controller (`controllers <= 1`, Keyboard & Mouse + 1 Pad)**: prefers `XInput(0)`
///   whenever connected — on Windows runtimes (Vodka / LARP / VIctory / Darner), `GameInput(0)` is
///   a virtual merged pad that also feeds WASD keyboard-to-gamepad fallback when the controller
///   stick is centered, whereas `XInput(0)` reads only the physical/Moonlight controller with zero
///   keyboard bleed-through. Native DualSense (no XInput) still falls back cleanly to `GameInput`.
/// * **Multiple controllers (`controllers >= 2`)**: keeps `sticky` while connected (and holds off
///   during the drop grace window so one missed read never hands Player 2 player 1's pad).
///   Otherwise, in order: a GameInput device that isn't player 1's, a second game user's pad,
///   XInput slots 2-4 (unless known to be player 1's), and XInput slot 1 when known not to be
///   player 1's.
pub fn pick_auto(cands: &[Cand], sticky: Option<Source>, sticky_lost: bool, controllers: usize) -> Option<Source> {
    if controllers <= 1 {
        if cands.iter().any(|c| c.source == Source::XInput(0) && c.connected) {
            return Some(Source::XInput(0));
        }
        if let Some(s) = sticky {
            if cands.iter().any(|c| c.source == s && c.connected) {
                return Some(s);
            } else if !sticky_lost {
                return None;
            }
        }
        return cands
            .iter()
            .filter(|c| c.connected && matches!(c.source, Source::GameInput(_) | Source::XInput(0)))
            .fold(None::<&Cand>, |b, c| match b {
                Some(b) if b.active_ms >= c.active_ms => Some(b),
                _ => Some(c),
            })
            .map(|c| c.source);
    }

    let eligible = |c: &Cand| c.connected && c.owner != Owner::Player1;
    if let Some(s) = sticky {
        if let Some(c) = cands.iter().find(|c| c.source == s && eligible(c)) {
            // A pad that never showed input (a runtime's keyboard stand-in pad, say) gives way to
            // one that does.
            let livelier = cands.iter().any(|o| o.source != s && eligible(o) && o.active_ms > c.active_ms && c.active_ms == 0);
            if !livelier {
                return Some(s);
            }
        } else if !sticky_lost {
            return None;
        }
    }
    // In each tier, the pad that showed input last; the first one when none has.
    let best = |f: &dyn Fn(&Cand) -> bool| {
        cands
            .iter()
            .filter(|c| c.connected && f(c))
            .fold(None::<&Cand>, |b, c| match b {
                Some(b) if b.active_ms >= c.active_ms => Some(b),
                _ => Some(c),
            })
            .map(|c| c.source)
    };
    best(&|c| matches!(c.source, Source::GameInput(_)) && c.owner == Owner::NotPlayer1)
        .or_else(|| best(&|c| matches!(c.source, Source::GameUser(1..=3))))
        .or_else(|| best(&|c| matches!(c.source, Source::XInput(1..=3)) && c.owner != Owner::Player1))
        .or_else(|| best(&|c| c.source == Source::XInput(0) && c.owner == Owner::NotPlayer1))
}

/// Physical controller count from connected GameInput and XInput readings: a single physical
/// controller often appears on both APIs at once, so take `max` rather than summing.
pub fn count_controllers(gi_connected: usize, xi_connected: usize) -> usize {
    gi_connected.max(xi_connected)
}

/// Whether a pad shows input.
pub fn active(p: &XInputGamepad) -> bool {
    p.buttons != 0
        || p.left_trigger > 64
        || p.right_trigger > 64
        || p.thumb_lx.unsigned_abs() > 16_000
        || p.thumb_ly.unsigned_abs() > 16_000
}

/// Press-by-press evidence of whether a device is player 1's: a press that the user-0 pad device
/// shows at the same time counts for, one it doesn't show counts against.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mirror {
    pub same: u16,
    pub other: u16,
}

impl Mirror {
    /// `buttons`: the device's buttons; `user0`: the user-0 pad device's buttons (same bits).
    pub fn observe(&mut self, buttons: u16, user0: u16) {
        if buttons == 0 {
            return;
        }
        if user0 & buttons == buttons {
            self.same = self.same.saturating_add(1);
        } else if user0 & buttons == 0 {
            self.other = self.other.saturating_add(1);
        }
    }
    pub fn owner(&self) -> Owner {
        if self.same == 0 && self.other == 0 {
            Owner::Unknown
        } else if self.same > self.other {
            Owner::Player1
        } else {
            Owner::NotPlayer1
        }
    }
}

/// How long Back (View / Create) is held on a pad to make it Player 2's when Auto can't tell the
/// pads apart.
pub const CLAIM_HOLD_MS: u64 = 1_000;

/// Tracks a held Back button per source, for claiming a pad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Claim {
    held: Option<(Source, u64)>,
}

impl Claim {
    /// `source`'s Back button is `down` at `now_ms`; returns the source once it has been held for
    /// [`CLAIM_HOLD_MS`].
    pub fn update(&mut self, source: Source, down: bool, now_ms: u64) -> Option<Source> {
        match (self.held, down) {
            (Some((s, since)), true) if s == source => {
                (now_ms.saturating_sub(since) >= CLAIM_HOLD_MS).then_some(source)
            }
            (_, true) => {
                self.held = Some((source, now_ms));
                None
            }
            (Some((s, _)), false) if s == source => {
                self.held = None;
                None
            }
            _ => None,
        }
    }
}

/// A GameInput reading as an XInput-style pad.
pub fn gi_to_xinput(g: &GameInputGamepad) -> XInputGamepad {
    let s = g.to_pad_state();
    let axis = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i16;
    XInputGamepad {
        buttons: s.buttons,
        left_trigger: s.left_trigger,
        right_trigger: s.right_trigger,
        thumb_lx: s.left_stick_x,
        thumb_ly: s.left_stick_y,
        thumb_rx: if g.right_x.is_finite() { axis(g.right_x) } else { 0 },
        thumb_ry: if g.right_y.is_finite() { axis(g.right_y) } else { 0 },
    }
}

/// One of the game's pad devices, as its update left it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GameUserPad {
    pub connected: bool,
    /// Bit = the game's button index.
    pub buttons: u32,
    /// Left x, left y, right x, right y (up positive).
    pub sticks: [f32; 4],
    pub lt: f32,
    pub rt: f32,
}

impl GameUserPad {
    pub fn to_xinput(&self) -> XInputGamepad {
        let axis = |v: f32| if v.is_finite() { (v.clamp(-1.0, 1.0) * 32767.0) as i16 } else { 0 };
        let trig = |v: f32| if v.is_finite() { (v.clamp(0.0, 1.0) * 255.0) as u8 } else { 0 };
        XInputGamepad {
            buttons: viper_rt::pad::device_to_xinput(self.buttons),
            left_trigger: trig(self.lt),
            right_trigger: trig(self.rt),
            thumb_lx: axis(self.sticks[0]),
            thumb_ly: axis(self.sticks[1]),
            thumb_rx: axis(self.sticks[2]),
            thumb_ry: axis(self.sticks[3]),
        }
    }
}

// --- Game memory and GameInput calls (Windows game build only) ----------------------------------

/// `GameInput_Get` (`0x0592_58A0`): `mov rax, [rip + g_GameInput]` at `+5`.
const RVA_GAMEINPUT_LOAD: u32 = 0x0592_58A5;
/// The game's IGameInput (created at start by `GameInput_Get`).
const RVA_G_GAMEINPUT: u32 = 0x09AB_15E8;
/// `Pad_Update` (`0x007A_4150`): `lea rcx, [rip + g_InputUsers]` before the user lookup.
const RVA_USERS_LEA: u32 = 0x007A_41AB;
/// `Pad_Update` (`0x007A_4150`): direct `call InputDevice_GetGamepadReading` (`0x0221_1B40`).
/// Stock bytes: `E8 0D D9 A6 01` (`0x007A_422E + 5 + 0x01A6_D90D = 0x0221_1B40`).
const RVA_PAD_GET_READING_CALL: u32 = 0x007A_422E;
/// `InputDevice_GetGamepadReading(entry, out_reading)`: reads one paired GameInput device for
/// `Pad_Update`. Hooking the call site at `RVA_PAD_GET_READING_CALL` intercepts only GTA VI's
/// `CPadDevice` polling (not `IGameInput::GetCurrentReading`, which Player 2 and VIper's menu
/// call directly, and not `viper_kbm`'s output hooks on `Pad_SetButton`/`Pad_SetTrigger`).
const RVA_GET_GAMEPAD_READING: u32 = 0x0221_1B40;
/// Stock 5-byte `call rel32` instruction at `RVA_PAD_GET_READING_CALL`.
const STOCK_PAD_GET_READING_CALL: [u8; 5] = [0xE8, 0x0D, 0xD9, 0xA6, 0x01];
/// The game's input users: user `i` at `+0x2A8 + 0xA0 * i` (up to 4); its paired devices are a
/// `u32` count at `+0x24` and an array pointer at `+0x28`, 72-byte entries, the IGameInputDevice at
/// entry `+0x20` (`InputUser_CollectGamepads` `0x0029_90A0`, `InputDevice_GetGamepadReading`
/// `0x0221_1B40`).
const RVA_INPUT_USERS: u32 = 0x09AB_3020;
const USER_FIRST: usize = 0x2A8;
const USER_STRIDE: usize = 0xA0;
const USER_DEVICE_COUNT: usize = 0x24;
const USER_DEVICES: usize = 0x28;
const DEVICE_ENTRY_STRIDE: usize = 72;
const DEVICE_ENTRY_DEVICE: usize = 0x20;
/// CPadDevice: user index `+0x2C`, triggers `+0x48`/`+0x4C` (analog[0], analog[1]).
const PAD_DEVICE_USER: usize = 0x2C;
const PAD_DEVICE_TRIGGERS: usize = 0x48;
/// `GameInputKindGamepad`.
const KIND_GAMEPAD: u32 = 0x0004_0000;

/// Whether `rva` holds `prefix` followed by a rel32 that lands on `target_rva`.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn rip_target_is(rva: u32, prefix: [u8; 3], target_rva: u32) -> bool {
    use viper_rt::link;
    let at = link::game_addr(rva);
    if !readable(at, 7) {
        return false;
    }
    // SAFETY: checked readable; code bytes of the linked game image.
    unsafe {
        let p = at as *const u8;
        if (0..3).any(|i| core::ptr::read_volatile(p.add(i)) != prefix[i]) {
            return false;
        }
        let rel = core::ptr::read_unaligned(p.add(3) as *const i32);
        (at as i64 + 7 + rel as i64) as usize == link::game_addr(target_rva)
    }
}

/// Whether `len` bytes at `addr` are committed and readable.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn readable(addr: usize, len: usize) -> bool {
    if addr < 0x10000 {
        return false;
    }
    let Some(r) = viper_rt::sys::query(addr) else { return false };
    r.readable() && addr + len <= r.base + r.size
}

/// Whether `f` is the address of code (a vtable entry worth calling).
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn code(f: usize) -> bool {
    f >= 0x10000 && viper_rt::sys::query(f).is_some_and(|r| r.executable())
}

/// Every source, read on demand. Holds one reference to each GameInput device it found.
pub struct Pads {
    /// 0 = not checked, 1 = the game's layout matches, 2 = it doesn't (GameInput and users off).
    layout: u8,
    /// GameInput devices found (IGameInputDevice pointers we hold a reference to) and their make.
    pub gi_devices: Vec<(usize, Make)>,
    /// Player 1's devices (user 0's paired devices), from the last scan; `None`: unreadable.
    pub p1_devices: Option<Vec<usize>>,
    /// Press evidence per GameInput device and per XInput slot.
    pub gi_mirror: [Mirror; MAX_GI_DEVICES],
    pub xi_mirror: [Mirror; 4],
    /// When each GameInput device / game user / XInput slot last showed input.
    pub gi_active: [u64; MAX_GI_DEVICES],
    pub user_active: [u64; 4],
    pub xi_active: [u64; 4],
    /// Checked vtable entries we may call (GetDevice, GetPreviousReading, GetDeviceInfo).
    can_discover: u8,
    /// Last controller count observed by `candidates()`.
    pub last_controller_count: usize,
}

impl Default for Pads {
    fn default() -> Self {
        Self::new()
    }
}

impl Pads {
    pub const fn new() -> Self {
        Self {
            layout: 0,
            gi_devices: Vec::new(),
            p1_devices: None,
            gi_mirror: [Mirror { same: 0, other: 0 }; MAX_GI_DEVICES],
            xi_mirror: [Mirror { same: 0, other: 0 }; 4],
            gi_active: [0; MAX_GI_DEVICES],
            user_active: [0; 4],
            xi_active: [0; 4],
            can_discover: 0,
            last_controller_count: 0,
        }
    }

    pub fn make_of(&self, s: Source) -> Option<Make> {
        match s {
            Source::GameInput(i) => self.gi_devices.get(i as usize).map(|d| d.1),
            _ => None,
        }
    }

    /// Whether the game build is the one these addresses are for.
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    fn layout_ok(&mut self) -> bool {
        if self.layout == 0 {
            let ok = viper_rt::link::is_linked()
                && rip_target_is(RVA_GAMEINPUT_LOAD, [0x48, 0x8B, 0x05], RVA_G_GAMEINPUT)
                && rip_target_is(RVA_USERS_LEA, [0x48, 0x8D, 0x0D], RVA_INPUT_USERS);
            self.layout = if ok { 1 } else { 2 };
            viper::log!("couch-coop: game pad layout {}", if ok { "found" } else { "not found (GameInput devices off)" });
        }
        self.layout == 1
    }

    /// The game's IGameInput, once the game made it.
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    fn game_input(&mut self) -> Option<usize> {
        if !self.layout_ok() {
            return None;
        }
        let at = viper_rt::link::game_addr(RVA_G_GAMEINPUT);
        // SAFETY: static data of the linked game image (layout checked).
        let gi = unsafe { core::ptr::read_volatile(at as *const usize) };
        (gi != 0 && readable(gi, 8)).then_some(gi)
    }

    /// Looks for GameInput gamepads not seen yet and refreshes player 1's device list. First the
    /// devices the game has paired with its four users, then (where the runtime allows it) the
    /// devices of the newest readings. Cheap enough for a few times a second.
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub fn scan(&mut self) {
        let Some(gi) = self.game_input() else { return };
        self.p1_devices = read_user_devices(0);
        for user in 0..4 {
            for dev in read_user_devices(user).unwrap_or_default() {
                // SAFETY: a device the game holds in its user table; AddRef (slot 1) gives us our
                // own reference before we keep the pointer.
                unsafe { self.adopt(dev, true) };
            }
        }
        // SAFETY: `gi` is the game's IGameInput; readings follow the GameInput v0 interfaces the game
        // itself calls (GetCurrentReading slot 4, GetPreviousReading slot 6; reading: Release 2,
        // GetDevice 6). The entries the game doesn't call itself are checked to be code first, once.
        unsafe {
            type Current = unsafe extern "system" fn(usize, u32, usize, *mut usize) -> i32;
            type Previous = unsafe extern "system" fn(usize, usize, u32, usize, *mut usize) -> i32;
            type GetDevice = unsafe extern "system" fn(usize, *mut usize);
            type Release = unsafe extern "system" fn(usize) -> u32;
            let vt = *(gi as *const *const usize);
            let current: Current = core::mem::transmute(*vt.add(4));
            let previous_ptr = *vt.add(6);
            let mut reading = 0usize;
            if current(gi, KIND_GAMEPAD, 0, &mut reading) < 0 || reading == 0 {
                return;
            }
            for _ in 0..16 {
                let rvt = *(reading as *const *const usize);
                let release: Release = core::mem::transmute(*rvt.add(2));
                if self.can_discover == 0 {
                    self.can_discover = if code(*rvt.add(6)) && code(previous_ptr) { 1 } else { 2 };
                }
                if self.can_discover != 1 {
                    release(reading);
                    return;
                }
                let get_device: GetDevice = core::mem::transmute(*rvt.add(6));
                let mut dev = 0usize;
                get_device(reading, &mut dev);
                if dev != 0 {
                    // GetDevice returned a reference: it becomes ours, or is released.
                    self.adopt(dev, false);
                }
                let previous: Previous = core::mem::transmute(previous_ptr);
                let mut prev = 0usize;
                let hr = previous(gi, reading, KIND_GAMEPAD, 0, &mut prev);
                release(reading);
                if hr < 0 || prev == 0 {
                    return;
                }
                reading = prev;
            }
            let rvt = *(reading as *const *const usize);
            core::mem::transmute::<usize, Release>(*rvt.add(2))(reading);
        }
    }

    /// Keeps `dev` (an IGameInputDevice) if it is new. `add_ref`: take a reference first (the
    /// pointer is borrowed); otherwise the caller's reference is handed over (released if unused).
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    unsafe fn adopt(&mut self, dev: usize, add_ref: bool) {
        type Ref = unsafe extern "system" fn(usize) -> u32;
        if !readable(dev, 8) {
            return;
        }
        let dvt = *(dev as *const *const usize);
        if !readable(dvt as usize, 32) || !code(*dvt.add(1)) || !code(*dvt.add(2)) {
            return;
        }
        let known = self.gi_devices.iter().any(|d| d.0 == dev);
        if known || self.gi_devices.len() >= MAX_GI_DEVICES {
            if !add_ref {
                core::mem::transmute::<usize, Ref>(*dvt.add(2))(dev);
            }
            return;
        }
        if add_ref {
            core::mem::transmute::<usize, Ref>(*dvt.add(1))(dev);
        }
        let make = device_make(dev);
        viper::log!("couch-coop: found GameInput pad #{} ({})", self.gi_devices.len() + 1, make.label());
        self.gi_devices.push((dev, make));
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    pub fn scan(&mut self) {}

    /// GameInput device `i`'s current reading (`None`: not connected or no reading).
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub fn read_gi(&mut self, i: usize) -> Option<XInputGamepad> {
        let dev = self.gi_devices.get(i)?.0;
        let gi = self.game_input()?;
        // SAFETY: as in `scan`; `dev` is a device we hold a reference to.
        unsafe {
            type Current = unsafe extern "system" fn(usize, u32, usize, *mut usize) -> i32;
            type State = unsafe extern "system" fn(usize, *mut GameInputGamepad) -> bool;
            type Release = unsafe extern "system" fn(usize) -> u32;
            let vt = *(gi as *const *const usize);
            let current: Current = core::mem::transmute(*vt.add(4));
            let mut reading = 0usize;
            if current(gi, KIND_GAMEPAD, dev, &mut reading) < 0 || reading == 0 {
                return None;
            }
            let rvt = *(reading as *const *const usize);
            let mut st = GameInputGamepad::default();
            let ok = core::mem::transmute::<usize, State>(*rvt.add(22))(reading, &mut st);
            core::mem::transmute::<usize, Release>(*rvt.add(2))(reading);
            ok.then(|| gi_to_xinput(&st))
        }
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    pub fn read_gi(&mut self, _i: usize) -> Option<XInputGamepad> {
        None
    }

    /// The game's pad device of `user` (0..=3), if connected.
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub fn read_user(&mut self, user: usize) -> Option<GameUserPad> {
        use viper_rt::layout::game as g;
        use viper_rt::link;
        if user >= g::PAD_DEVICE_COUNT || !link::is_linked() {
            return None;
        }
        let dev = link::game_addr(g::PAD_DEVICES) + user * g::PAD_DEVICE_STRIDE;
        // SAFETY: static data of the linked game image; the vtable check rejects anything else.
        unsafe {
            use core::ptr::read_volatile as rd;
            if rd(dev as *const usize) != link::game_addr(g::PAD_DEVICE_VTABLE) {
                return None;
            }
            if rd((dev + PAD_DEVICE_USER) as *const i32) != user as i32 {
                return None;
            }
            let pad = GameUserPad {
                connected: rd((dev + g::PAD_DEVICE_CONNECTED) as *const u8) == 1,
                buttons: rd((dev + g::PAD_DEVICE_BUTTONS) as *const u32),
                sticks: [
                    rd((dev + g::PAD_DEVICE_STICKS) as *const f32),
                    -rd((dev + g::PAD_DEVICE_STICKS + 4) as *const f32),
                    rd((dev + g::PAD_DEVICE_STICKS + 8) as *const f32),
                    -rd((dev + g::PAD_DEVICE_STICKS + 12) as *const f32),
                ],
                lt: rd((dev + PAD_DEVICE_TRIGGERS) as *const f32),
                rt: rd((dev + PAD_DEVICE_TRIGGERS + 4) as *const f32),
            };
            pad.connected.then_some(pad)
        }
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    pub fn read_user(&mut self, _user: usize) -> Option<GameUserPad> {
        None
    }

    /// Reads one source.
    pub fn read(&mut self, s: Source) -> Option<XInputGamepad> {
        match s {
            Source::XInput(i) => xinput(i),
            Source::GameInput(i) => self.read_gi(i as usize),
            Source::GameUser(u) => self.read_user(u as usize).map(|p| p.to_xinput()),
        }
    }

    /// Every source with what is known about it; updates the press evidence. Also returns how many
    /// controllers there are at most (the larger of the GameInput and XInput counts).
    pub fn candidates(&mut self, now_ms: u64) -> (Vec<Cand>, usize) {
        let user0 = self.read_user(0).map(|p| p.to_xinput().buttons).unwrap_or(0);
        let mut out = Vec::new();
        let mut gi_count = 0;
        for i in 0..self.gi_devices.len() {
            let pad = self.read_gi(i);
            if let Some(p) = &pad {
                gi_count += 1;
                self.gi_mirror[i].observe(p.buttons, user0);
                if active(p) {
                    self.gi_active[i] = now_ms;
                }
            }
            let dev = self.gi_devices[i].0;
            let owner = match &self.p1_devices {
                Some(p1) if table_tells(p1, &self.gi_devices) => {
                    if p1.contains(&dev) {
                        Owner::Player1
                    } else {
                        Owner::NotPlayer1
                    }
                }
                _ => self.gi_mirror[i].owner(),
            };
            out.push(Cand { source: Source::GameInput(i as u8), connected: pad.is_some(), owner, active_ms: self.gi_active[i] });
        }
        for u in 1..4u8 {
            let pad = self.read_user(u as usize).map(|p| p.to_xinput());
            if pad.as_ref().is_some_and(active) {
                self.user_active[u as usize] = now_ms;
            }
            out.push(Cand {
                source: Source::GameUser(u),
                connected: pad.is_some(),
                owner: Owner::NotPlayer1,
                active_ms: self.user_active[u as usize],
            });
        }
        let mut xi_count = 0;
        for i in 0..4u8 {
            let pad = xinput(i);
            if let Some(p) = &pad {
                xi_count += 1;
                self.xi_mirror[i as usize].observe(p.buttons, user0);
                if active(p) {
                    self.xi_active[i as usize] = now_ms;
                }
            }
            out.push(Cand {
                source: Source::XInput(i),
                connected: pad.is_some(),
                owner: self.xi_mirror[i as usize].owner(),
                active_ms: self.xi_active[i as usize],
            });
        }
        let controllers = count_controllers(gi_count, xi_count);
        self.last_controller_count = controllers;
        (out, controllers)
    }
}

// --- Player 1 pad suppression ("Block P2 Pad from P1") ------------------------------------------

/// Which controller reading(s) to neutralize inside GTA VI's `Pad_Update` so Player 2's
/// controller does not also move Player 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuppressTarget {
    /// Pass every controller reading straight through to `Pad_Update`.
    None,
    /// Neutralize only this specific `IGameInputDevice*` pointer (leaves P1's controller and K&M
    /// completely untouched).
    Device(usize),
    /// Neutralize every device reading inside `Pad_Update` (used in 1-controller K&M + 1 Pad
    /// setups so virtual/Moonlight/Vodka GameInput wrappers or mid-session reconnects can never
    /// leak P2 input into P1 through a device-pointer mismatch, while `viper_kbm` keeps working).
    AllUser0,
}

/// Outcome of installing the `Pad_Update` call-site hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookInstall {
    Installed,
    AlreadyPatched,
    Failed,
}

/// Decides which controller (if any) should be suppressed from GTA VI's Player 1 input.
#[allow(clippy::too_many_arguments)]
pub fn resolve_suppress_target(
    enabled: bool,
    coop_active: bool,
    menu_open: bool,
    p2_is_keyboard: bool,
    p2_source: Option<Source>,
    gi_devices: &[(usize, Make)],
    p1_devices: Option<&[usize]>,
    controller_count: usize,
) -> SuppressTarget {
    if !enabled || !coop_active || menu_open || p2_is_keyboard {
        return SuppressTarget::None;
    }
    let Some(src) = p2_source else {
        return SuppressTarget::None;
    };
    let single_pad = controller_count <= 1 && p1_devices.is_none_or(|p1| p1.len() <= 1);
    match src {
        Source::GameInput(idx) => {
            if single_pad {
                // Single-controller K&M + 1 Pad setup: there is no P1 controller to preserve, so
                // neutralizing all User 0 GameInput readings avoids any virtual/Moonlight COM
                // wrapper pointer mismatch while keeping `viper_kbm` fully functional.
                SuppressTarget::AllUser0
            } else {
                match gi_devices.get(idx as usize).map(|d| d.0) {
                    Some(dev) if dev != 0 => SuppressTarget::Device(dev),
                    _ => SuppressTarget::None,
                }
            }
        }
        Source::GameUser(_) => {
            // Game users 1..=3 are already separate from Player 1 (user 0).
            SuppressTarget::None
        }
        Source::XInput(slot) => {
            if single_pad {
                SuppressTarget::AllUser0
            } else if slot == 0 {
                // Multi-pad setup with P2 explicitly forced to XInput(0): only suppress if User 0
                // has a single paired device pointer so we never silence a second pad on User 0.
                if let Some([dev]) = p1_devices {
                    if *dev != 0 {
                        return SuppressTarget::Device(*dev);
                    }
                }
                SuppressTarget::None
            } else {
                // Multi-pad XInput 2..4: don't blindly suppress User 0 (Auto / GameInput mode
                // provides the exact `IGameInputDevice*` when two pads share User 0).
                SuppressTarget::None
            }
        }
    }
}

/// Returns `true` when `Pad_Update`'s reading for `entry_dev` (`*(usize*)(entry + 0x20)`) should
/// be replaced with a neutral zeroed `IGameInputReading`.
pub fn should_neutralize_entry(target: SuppressTarget, entry_dev: usize) -> bool {
    match target {
        SuppressTarget::None => false,
        SuppressTarget::Device(dev) => dev != 0 && entry_dev == dev,
        SuppressTarget::AllUser0 => true,
    }
}

/// Minimal COM vtable for a synthetic neutral `IGameInputReading`.
///
/// Immediately after calling `InputDevice_GetGamepadReading` (`0x0221_1B40`), `Pad_Update` only
/// invokes two methods on the returned reading:
/// - slot 22 (`+0xB0`): `GetGamepadState(this, *mut GameInputGamepad) -> u8`
/// - slot 2 (`+0x10`): `Release(this) -> u32`
///
/// Returning a neutral reading (instead of NULL) keeps `Pad_Update`'s `v7 = 1` path running so
/// `Pad_SetButton` / `Pad_SetTrigger` / `Pad_SetLeftStick` / `Pad_SetRightStick` still execute
/// every frame — which clears any held P2 state AND keeps `viper_kbm` working for Player 1!
#[repr(C)]
struct NeutralVtable {
    query_interface: unsafe extern "system" fn(usize, usize, *mut usize) -> i32,
    add_ref: unsafe extern "system" fn(usize) -> u32,
    release: unsafe extern "system" fn(usize) -> u32,
    unused: [unsafe extern "system" fn(usize) -> usize; 19],
    get_gamepad_state: unsafe extern "system" fn(usize, *mut GameInputGamepad) -> u8,
}

#[repr(C)]
struct NeutralReading {
    vtable: *const NeutralVtable,
}

// SAFETY: `NeutralReading` is immutable static COM metadata with no interior mutability.
unsafe impl Sync for NeutralReading {}

unsafe extern "system" fn neutral_qi(_this: usize, _riid: usize, out: *mut usize) -> i32 {
    if !out.is_null() {
        core::ptr::write(out, 0);
    }
    0x8000_4002u32 as i32 // E_NOINTERFACE
}

unsafe extern "system" fn neutral_add_ref(_this: usize) -> u32 {
    1
}

unsafe extern "system" fn neutral_release(_this: usize) -> u32 {
    1
}

unsafe extern "system" fn neutral_stub(_this: usize) -> usize {
    0
}

unsafe extern "system" fn neutral_get_gamepad_state(
    _this: usize,
    out: *mut GameInputGamepad,
) -> u8 {
    if !out.is_null() {
        core::ptr::write(out, GameInputGamepad::default());
    }
    1
}

static NEUTRAL_VTABLE: NeutralVtable = NeutralVtable {
    query_interface: neutral_qi,
    add_ref: neutral_add_ref,
    release: neutral_release,
    unused: [neutral_stub; 19],
    get_gamepad_state: neutral_get_gamepad_state,
};

static NEUTRAL_READING: NeutralReading = NeutralReading {
    vtable: &NEUTRAL_VTABLE,
};

const SUPPRESS_MODE_NONE: u8 = 0;
const SUPPRESS_MODE_DEVICE: u8 = 1;
const SUPPRESS_MODE_ALL_USER0: u8 = 2;

static SUPPRESS_MODE: core::sync::atomic::AtomicU8 =
    core::sync::atomic::AtomicU8::new(SUPPRESS_MODE_NONE);
static SUPPRESS_DEV: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static NEUTRALIZED_COUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Updates the active suppression target read by the `Pad_Update` hook.
pub fn set_p1_block_target(target: SuppressTarget) {
    use core::sync::atomic::Ordering;
    match target {
        SuppressTarget::None => {
            SUPPRESS_MODE.store(SUPPRESS_MODE_NONE, Ordering::Release);
            SUPPRESS_DEV.store(0, Ordering::Release);
        }
        SuppressTarget::Device(dev) => {
            SUPPRESS_DEV.store(dev, Ordering::Release);
            SUPPRESS_MODE.store(SUPPRESS_MODE_DEVICE, Ordering::Release);
        }
        SuppressTarget::AllUser0 => {
            SUPPRESS_DEV.store(0, Ordering::Release);
            SUPPRESS_MODE.store(SUPPRESS_MODE_ALL_USER0, Ordering::Release);
        }
    }
}

/// Number of `Pad_Update` readings neutralized so far (diagnostics).
pub fn p1_block_neutralized_count() -> u32 {
    NEUTRALIZED_COUNT.load(core::sync::atomic::Ordering::Relaxed)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod p1_block_hook {
    use super::*;
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
    use viper_rt::hooks::{self, CallSite, HookStatus};

    const STATE_UNINSTALLED: u8 = 0;
    const STATE_INSTALLED: u8 = 1;
    const STATE_ALREADY_PATCHED: u8 = 2;
    const STATE_FAILED: u8 = 3;

    static HOOK_STATE: AtomicU8 = AtomicU8::new(STATE_UNINSTALLED);
    static ORIG_GET_GAMEPAD_READING: AtomicUsize = AtomicUsize::new(0);
    static PATCHED_CALL_BYTES: [AtomicU8; 5] = [
        AtomicU8::new(0),
        AtomicU8::new(0),
        AtomicU8::new(0),
        AtomicU8::new(0),
        AtomicU8::new(0),
    ];

    unsafe extern "system" fn hook_pad_get_gamepad_reading(
        entry: usize,
        out_reading: *mut usize,
    ) -> usize {
        let mode = SUPPRESS_MODE.load(Ordering::Acquire);
        if mode != SUPPRESS_MODE_NONE && !out_reading.is_null() {
            let target = match mode {
                SUPPRESS_MODE_DEVICE => SuppressTarget::Device(SUPPRESS_DEV.load(Ordering::Acquire)),
                SUPPRESS_MODE_ALL_USER0 => SuppressTarget::AllUser0,
                _ => SuppressTarget::None,
            };
            let entry_dev = if entry >= 0x10000 {
                // `entry` is a live 72-byte device entry in `g_InputUsers`; `+0x20` holds its
                // `IGameInputDevice*`.
                core::ptr::read_volatile((entry + DEVICE_ENTRY_DEVICE) as *const usize)
            } else {
                0
            };
            if should_neutralize_entry(target, entry_dev) {
                NEUTRALIZED_COUNT.fetch_add(1, Ordering::Relaxed);
                core::ptr::write_volatile(
                    out_reading,
                    &NEUTRAL_READING as *const NeutralReading as usize,
                );
                return 0;
            }
        }
        let orig_addr = ORIG_GET_GAMEPAD_READING.load(Ordering::Acquire);
        if orig_addr == 0 {
            return 0;
        }
        let orig: unsafe extern "system" fn(usize, *mut usize) -> usize =
            core::mem::transmute(orig_addr);
        orig(entry, out_reading)
    }

    pub fn install() -> HookInstall {
        match HOOK_STATE.load(Ordering::Acquire) {
            STATE_INSTALLED => return HookInstall::Installed,
            STATE_ALREADY_PATCHED => return HookInstall::AlreadyPatched,
            STATE_FAILED => return HookInstall::Failed,
            _ => {}
        }
        let base = hooks::game_base();
        if base == 0 {
            return HookInstall::Failed;
        }
        let size = hooks::game_size();
        ORIG_GET_GAMEPAD_READING.store(
            base.wrapping_add(RVA_GET_GAMEPAD_READING as usize),
            Ordering::Release,
        );
        let site = CallSite {
            call_rva: RVA_PAD_GET_READING_CALL,
            original_rva: RVA_GET_GAMEPAD_READING,
            replacement: hook_pad_get_gamepad_reading as *const c_void,
        };
        // SAFETY: `base..base+size` is the linked game image; `redirect_with_tail_jumps` verifies
        // the exact stock `call 0x0221_1B40` bytes (`E8 0D D9 A6 01`) before patching.
        match unsafe { hooks::redirect_with_tail_jumps(base, size, &[site], &[]) } {
            Ok(HookStatus::Installed) => {
                // Record the 5 bytes written at `RVA_PAD_GET_READING_CALL` so `uninstall` can
                // verify and cleanly restore stock bytes on hot-reload / shutdown.
                let at = (base + RVA_PAD_GET_READING_CALL as usize) as *const u8;
                for (i, slot) in PATCHED_CALL_BYTES.iter().enumerate() {
                    let b = unsafe { core::ptr::read_volatile(at.add(i)) };
                    slot.store(b, Ordering::Release);
                }
                HOOK_STATE.store(STATE_INSTALLED, Ordering::Release);
                viper::log!(
                    "couch-coop: P1 pad-block hook installed at {:#010x} -> {:#010x}",
                    RVA_PAD_GET_READING_CALL,
                    RVA_GET_GAMEPAD_READING
                );
                HookInstall::Installed
            }
            Ok(HookStatus::AlreadyPatched) => {
                HOOK_STATE.store(STATE_ALREADY_PATCHED, Ordering::Release);
                viper::log!(
                    "couch-coop: P1 pad-block call site {:#010x} already patched",
                    RVA_PAD_GET_READING_CALL
                );
                HookInstall::AlreadyPatched
            }
            Err(e) => {
                HOOK_STATE.store(STATE_FAILED, Ordering::Release);
                viper::log!("couch-coop: P1 pad-block hook failed: {e}");
                HookInstall::Failed
            }
        }
    }

    pub fn uninstall() {
        set_p1_block_target(SuppressTarget::None);
        if HOOK_STATE.load(Ordering::Acquire) != STATE_INSTALLED {
            return;
        }
        let base = hooks::game_base();
        if base == 0 {
            return;
        }
        let size = hooks::game_size();
        let mut patched = [0u8; 5];
        for (i, slot) in PATCHED_CALL_BYTES.iter().enumerate() {
            patched[i] = slot.load(Ordering::Acquire);
        }
        // SAFETY: restores the exact verified stock `call 0x0221_1B40` instruction and flushes
        // the instruction cache.
        match unsafe {
            hooks::patch_bytes(
                base,
                size,
                RVA_PAD_GET_READING_CALL,
                &STOCK_PAD_GET_READING_CALL,
                &patched,
                false,
            )
        } {
            Ok(_) => {
                HOOK_STATE.store(STATE_UNINSTALLED, Ordering::Release);
                viper::log!(
                    "couch-coop: P1 pad-block hook restored at {:#010x}",
                    RVA_PAD_GET_READING_CALL
                );
            }
            Err(e) => {
                viper::log!("couch-coop: P1 pad-block hook restore failed: {e}");
            }
        }
    }

    pub fn is_installed() -> bool {
        HOOK_STATE.load(Ordering::Acquire) == STATE_INSTALLED
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod p1_block_hook {
    use super::HookInstall;
    pub fn install() -> HookInstall {
        HookInstall::Installed
    }
    pub fn uninstall() {}
    pub fn is_installed() -> bool {
        false
    }
}

/// Installs the verified `Pad_Update -> InputDevice_GetGamepadReading` hook (idempotent).
pub fn install_p1_block_hook() -> HookInstall {
    p1_block_hook::install()
}

/// Disables suppression and restores the stock `Pad_Update` call site on mod unload.
pub fn uninstall_p1_block_hook() {
    p1_block_hook::uninstall()
}

/// Returns `true` if our `Pad_Update` suppression hook is currently installed.
pub fn p1_block_hook_installed() -> bool {
    p1_block_hook::is_installed()
}

/// Whether player 1's paired-device list tells pads apart: it names some devices but not all of
/// them (a runtime that pairs every pad with player 1 lists all of them).
pub fn table_tells(p1: &[usize], devices: &[(usize, Make)]) -> bool {
    !p1.is_empty() && devices.iter().any(|d| !p1.contains(&d.0))
}

/// XInput slot `i`, only while the game window has focus (XInput reads the pad whatever window
/// is in front; GameInput and the game's own pads follow the game's focus handling).
fn xinput(i: u8) -> Option<XInputGamepad> {
    viper_rt::win32::focused_window()?;
    viper_rt::win32::xinput_get_state(i as u32).map(|x| x.gamepad)
}

/// The IGameInputDevice pointers paired with game user `user` (`None`: the table can't be read).
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn read_user_devices(user: usize) -> Option<Vec<usize>> {
    let u = viper_rt::link::game_addr(RVA_INPUT_USERS) + USER_FIRST + USER_STRIDE * user;
    if !readable(u, USER_DEVICES + 8) {
        return None;
    }
    // SAFETY: static data of the linked game image (layout checked by the caller); the entry array
    // is checked readable before it is read, and the pointers in it are only compared, never called.
    unsafe {
        use core::ptr::read_volatile as rd;
        let count = rd((u + USER_DEVICE_COUNT) as *const u32) as usize;
        if count == 0 {
            return Some(Vec::new());
        }
        if count > 16 {
            return None;
        }
        let entries = rd((u + USER_DEVICES) as *const usize);
        if !readable(entries, count * DEVICE_ENTRY_STRIDE) {
            return None;
        }
        Some(
            (0..count)
                .map(|i| rd((entries + i * DEVICE_ENTRY_STRIDE + DEVICE_ENTRY_DEVICE) as *const usize))
                .filter(|&d| d != 0)
                .collect(),
        )
    }
}

/// The make of a GameInput device (GetDeviceInfo, slot 3: vendor id at `+4`).
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
unsafe fn device_make(dev: usize) -> Make {
    let dvt = *(dev as *const *const usize);
    let f = *dvt.add(3);
    if !code(f) {
        return Make::Unknown;
    }
    let info = core::mem::transmute::<usize, unsafe extern "system" fn(usize) -> usize>(f)(dev);
    if !readable(info, 8) {
        return Make::Unknown;
    }
    Make::from_vendor(core::ptr::read_unaligned((info + 4) as *const u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(source: Source, connected: bool, owner: Owner) -> Cand {
        Cand { source, connected, owner, active_ms: 0 }
    }

    #[test]
    fn auto_prefers_the_pad_that_is_used_over_a_silent_stand_in() {
        // Two pads not paired with player 1: a keyboard stand-in pad (never pressed) found first.
        let mut real = c(Source::GameInput(2), true, Owner::NotPlayer1);
        let stand_in = c(Source::GameInput(1), true, Owner::NotPlayer1);
        assert_eq!(pick_auto(&[stand_in, real], None, true, 2), Some(Source::GameInput(1)), "nothing pressed yet");
        real.active_ms = 500;
        assert_eq!(pick_auto(&[stand_in, real], None, true, 2), Some(Source::GameInput(2)));
        assert_eq!(pick_auto(&[stand_in, real], Some(Source::GameInput(1)), false, 2), Some(Source::GameInput(2)), "switches off the silent one");
        let mut used = stand_in;
        used.active_ms = 100;
        assert_eq!(pick_auto(&[used, real], Some(Source::GameInput(1)), false, 2), Some(Source::GameInput(1)), "a used pad is kept");
    }

    #[test]
    fn auto_takes_a_gameinput_pad_that_isnt_player_ones() {
        // Xbox (player 1, also on XInput 1) + DualSense (GameInput only).
        let cands = [
            c(Source::GameInput(0), true, Owner::Player1),
            c(Source::GameInput(1), true, Owner::NotPlayer1),
            c(Source::XInput(0), true, Owner::Unknown),
        ];
        assert_eq!(pick_auto(&cands, None, true, 2), Some(Source::GameInput(1)));
        // DualSense is player 1, the Xbox pad is player 2's: still the GameInput device.
        let cands = [
            c(Source::GameInput(0), true, Owner::NotPlayer1),
            c(Source::GameInput(1), true, Owner::Player1),
            c(Source::XInput(0), true, Owner::Unknown),
        ];
        assert_eq!(pick_auto(&cands, None, true, 2), Some(Source::GameInput(0)));
    }

    #[test]
    fn auto_never_falls_back_to_player_ones_pad_when_there_are_two() {
        // Without GameInput: the old Auto fell back to XInput 1, player 1's pad.
        let cands = [c(Source::XInput(0), true, Owner::Player1)];
        assert_eq!(pick_auto(&cands, None, true, 2), None);
        let cands = [c(Source::XInput(0), true, Owner::Unknown), c(Source::XInput(1), true, Owner::Unknown)];
        assert_eq!(pick_auto(&cands, None, true, 2), Some(Source::XInput(1)));
        // Only one controller (player 1 on mouse and keyboard): prefers XInput(0) over GameInput(0)
        // when XInput(0) is connected (avoids runtime keyboard-fallback bleed into GameInput(0)).
        let cands = [c(Source::GameInput(0), true, Owner::Player1), c(Source::XInput(0), true, Owner::Player1)];
        assert_eq!(pick_auto(&cands, None, true, 1), Some(Source::XInput(0)));
        // Single DualSense visible only on GameInput (XInput disconnected): picks GameInput(0).
        let cands_gi_only = [c(Source::GameInput(0), true, Owner::Player1), c(Source::XInput(0), false, Owner::Unknown)];
        assert_eq!(pick_auto(&cands_gi_only, None, true, 1), Some(Source::GameInput(0)));
    }

    #[test]
    fn auto_prefers_a_second_game_user_over_xinput() {
        let cands = [c(Source::GameUser(1), true, Owner::NotPlayer1), c(Source::XInput(1), true, Owner::Unknown)];
        assert_eq!(pick_auto(&cands, None, true, 2), Some(Source::GameUser(1)));
    }

    #[test]
    fn auto_keeps_its_device_through_dropped_reads() {
        let cands = [c(Source::GameInput(1), false, Owner::NotPlayer1), c(Source::XInput(1), true, Owner::Unknown)];
        assert_eq!(pick_auto(&cands, Some(Source::GameInput(1)), false, 2), None, "inside the grace time");
        assert_eq!(pick_auto(&cands, Some(Source::GameInput(1)), true, 2), Some(Source::XInput(1)));
        let cands = [c(Source::GameInput(1), true, Owner::NotPlayer1)];
        assert_eq!(pick_auto(&cands, Some(Source::GameInput(1)), false, 2), Some(Source::GameInput(1)));
    }

    #[test]
    fn mirror_tells_player_ones_pad_from_player_twos() {
        let mut m = Mirror::default();
        assert_eq!(m.owner(), Owner::Unknown);
        m.observe(0, 0x1000);
        assert_eq!(m.owner(), Owner::Unknown, "no press: no evidence");
        m.observe(0x1000, 0x1000);
        assert_eq!(m.owner(), Owner::Player1);
        m.observe(0x2000, 0);
        m.observe(0x2000, 0);
        assert_eq!(m.owner(), Owner::NotPlayer1);
        let mut m = Mirror::default();
        m.observe(0x1000, 0x3000);
        assert_eq!(m.owner(), Owner::Player1, "player 1 pressing more at once still counts");
    }

    #[test]
    fn gameinput_and_game_user_pads_map_to_xinput() {
        let g = GameInputGamepad { buttons: 0x0004 | 0x0400, left_trigger: 1.0, right_trigger: 0.5, left_x: -1.0, left_y: 1.0, right_x: 0.5, right_y: -0.25 };
        let x = gi_to_xinput(&g);
        assert_eq!(x.buttons, viper_rt::pad::BTN_A | viper_rt::pad::BTN_LB);
        assert_eq!((x.left_trigger, x.right_trigger), (255, 127));
        assert_eq!((x.thumb_lx, x.thumb_ly), (-32767, 32767));
        assert_eq!((x.thumb_rx, x.thumb_ry), (16383, -8191));
        let u = GameUserPad { connected: true, buttons: 1 << 6, sticks: [0.0, 1.0, f32::NAN, -1.0], lt: 0.0, rt: 1.0 };
        let x = u.to_xinput();
        assert_eq!(x.buttons, viper_rt::pad::BTN_A);
        assert_eq!((x.thumb_ly, x.thumb_rx, x.thumb_ry, x.right_trigger), (32767, 0, -32767, 255));
    }

    #[test]
    fn user_table_counts_only_when_it_splits_the_pads() {
        let devs = [(0x100, Make::Xbox), (0x200, Make::PlayStation)];
        assert!(table_tells(&[0x100], &devs));
        assert!(!table_tells(&[0x100, 0x200], &devs), "every pad paired with player 1");
        assert!(!table_tells(&[], &devs), "nothing paired");
    }

    #[test]
    fn claim_needs_a_held_back_button() {
        let mut c = Claim::default();
        assert_eq!(c.update(Source::GameInput(1), true, 0), None);
        assert_eq!(c.update(Source::GameInput(1), true, CLAIM_HOLD_MS - 1), None);
        assert_eq!(c.update(Source::GameInput(1), true, CLAIM_HOLD_MS), Some(Source::GameInput(1)));
        let mut c = Claim::default();
        c.update(Source::GameInput(1), true, 0);
        c.update(Source::GameInput(1), false, 500);
        assert_eq!(c.update(Source::GameInput(1), true, CLAIM_HOLD_MS), None, "let go: starts again");
    }

    #[test]
    fn makes_by_vendor() {
        assert_eq!(Make::from_vendor(0x054C), Make::PlayStation);
        assert_eq!(Make::from_vendor(0x045E), Make::Xbox);
        assert_eq!(Make::from_vendor(0), Make::Unknown);
        assert_eq!(Source::GameInput(0).label(Some(Make::Unknown)), "Controller #1 (GameInput)");
        assert_eq!(Source::GameInput(1).label(Some(Make::PlayStation)), "Controller #2 (PlayStation)");
        assert_eq!(Source::XInput(0).label(None), "XInput controller 1");
    }

    #[test]
    fn neutral_vtable_offsets_and_state_zeroing() {
        // Pad_Update calls vtable+0xB0 (GetGamepadState, slot 22) and vtable+0x10 (Release, slot 2).
        assert_eq!(core::mem::offset_of!(NeutralVtable, release), 0x10);
        assert_eq!(core::mem::offset_of!(NeutralVtable, get_gamepad_state), 0xB0);

        let mut dirty = GameInputGamepad {
            buttons: 0xFFFF,
            left_trigger: 1.0,
            right_trigger: 0.75,
            left_x: -0.9,
            left_y: 0.8,
            right_x: 0.5,
            right_y: -0.4,
        };
        let this = &NEUTRAL_READING as *const NeutralReading as usize;
        // SAFETY: calling our own static COM vtable slots on a valid stack `GameInputGamepad`.
        unsafe {
            let ok = ((*NEUTRAL_READING.vtable).get_gamepad_state)(this, &mut dirty);
            assert_eq!(ok, 1);
            assert_eq!(dirty.buttons, 0);
            assert_eq!(dirty.left_trigger, 0.0);
            assert_eq!(dirty.right_trigger, 0.0);
            assert_eq!(dirty.left_x, 0.0);
            assert_eq!(dirty.left_y, 0.0);
            assert_eq!(dirty.right_x, 0.0);
            assert_eq!(dirty.right_y, 0.0);
            assert_eq!(((*NEUTRAL_READING.vtable).release)(this), 1);
        }
    }

    #[test]
    fn auto_keeps_single_controller_even_when_mirror_marked_player1() {
        // 1 physical controller visible on both GameInput(0) (runtime merged pad) and XInput(0):
        // controller count is 1 (never double-counted as 2!), Auto picks/upgrades to XInput(0)
        // so P1's WASD keyboard fallback never bleeds into P2, and suppression stays AllUser0.
        assert_eq!(count_controllers(1, 1), 1);
        assert_eq!(count_controllers(1, 0), 1);
        assert_eq!(count_controllers(2, 1), 2);
        assert_eq!(count_controllers(1, 2), 2);

        let cands_both = [
            c(Source::GameInput(0), true, Owner::Player1),
            c(Source::XInput(0), true, Owner::Player1),
        ];
        assert_eq!(
            pick_auto(&cands_both, None, true, count_controllers(1, 1)),
            Some(Source::XInput(0)),
            "1-pad setup prefers XInput(0) over keyboard-merged GameInput(0)"
        );
        // Even if sticky was previously GameInput(0), immediately upgrades to XInput(0).
        assert_eq!(
            pick_auto(&cands_both, Some(Source::GameInput(0)), false, 1),
            Some(Source::XInput(0)),
        );
        // Even AFTER AllUser0 blocking makes gi_mirror report Owner::NotPlayer1, still keeps XInput(0)!
        let cands_after_block = [
            c(Source::GameInput(0), true, Owner::NotPlayer1),
            c(Source::XInput(0), true, Owner::NotPlayer1),
        ];
        assert_eq!(
            pick_auto(&cands_after_block, Some(Source::XInput(0)), false, 1),
            Some(Source::XInput(0)),
        );
        assert_eq!(
            resolve_suppress_target(
                true,
                true,
                false,
                false,
                Some(Source::XInput(0)),
                &[(0x1000, Make::Unknown)],
                Some(&[0x1000]),
                count_controllers(1, 1),
            ),
            SuppressTarget::AllUser0,
        );

        // Single DualSense visible ONLY on GameInput (XInput(0) disconnected): stays sticky on
        // GameInput(0) even when Mirror marked Owner::Player1 (zero 600ms dropouts).
        let cands_gi_only = [
            c(Source::GameInput(0), true, Owner::Player1),
            c(Source::XInput(0), false, Owner::Unknown),
        ];
        assert_eq!(
            pick_auto(&cands_gi_only, Some(Source::GameInput(0)), false, count_controllers(1, 0)),
            Some(Source::GameInput(0)),
            "sticky single GameInput-only pad must never drop inside grace window"
        );
        assert_eq!(
            pick_auto(&cands_gi_only, Some(Source::GameInput(0)), true, 1),
            Some(Source::GameInput(0)),
        );
    }

    #[test]
    fn suppress_target_respects_toggle_active_menu_and_keyboard() {
        let devs = [(0x1000, Make::Xbox)];
        let p1 = [0x1000];
        // Active K&M + 1 Pad -> AllUser0 (immune to Moonlight/Vodka COM wrapper pointer mismatches).
        assert_eq!(
            resolve_suppress_target(true, true, false, false, Some(Source::GameInput(0)), &devs, Some(&p1), 1),
            SuppressTarget::AllUser0,
        );
        assert!(should_neutralize_entry(SuppressTarget::AllUser0, 0x9999));
        // Even after a Moonlight reconnect left a stale pointer in gi_devices (len 2) while only 1 pad is live:
        let devs_reconnected = [(0x1000, Make::Other), (0x2000, Make::Other)];
        assert_eq!(
            resolve_suppress_target(true, true, false, false, Some(Source::GameInput(1)), &devs_reconnected, Some(&[0x2000]), 1),
            SuppressTarget::AllUser0,
        );
        // Toggle off -> None.
        assert_eq!(
            resolve_suppress_target(false, true, false, false, Some(Source::GameInput(0)), &devs, Some(&p1), 1),
            SuppressTarget::None,
        );
        // Co-op inactive -> None.
        assert_eq!(
            resolve_suppress_target(true, false, false, false, Some(Source::GameInput(0)), &devs, Some(&p1), 1),
            SuppressTarget::None,
        );
        // Mod menu open -> None (never locks out menus).
        assert_eq!(
            resolve_suppress_target(true, true, true, false, Some(Source::GameInput(0)), &devs, Some(&p1), 1),
            SuppressTarget::None,
        );
        // P2 using Keyboard (IJKL) -> None.
        assert_eq!(
            resolve_suppress_target(true, true, false, true, Some(Source::GameInput(0)), &devs, Some(&p1), 1),
            SuppressTarget::None,
        );
        // No P2 source yet -> None.
        assert_eq!(
            resolve_suppress_target(true, true, false, false, None, &devs, Some(&p1), 1),
            SuppressTarget::None,
        );
    }

    #[test]
    fn suppress_target_matches_p2_gameinput_device_only() {
        // Two controllers merged into User 0 (e.g. Xbox P1 + DualSense P2): only P2's device
        // pointer is neutralized; P1's controller passes straight through!
        let devs = [(0x1111, Make::Xbox), (0x2222, Make::PlayStation)];
        let p1 = [0x1111, 0x2222];
        let target = resolve_suppress_target(
            true,
            true,
            false,
            false,
            Some(Source::GameInput(1)),
            &devs,
            Some(&p1),
            2,
        );
        assert_eq!(target, SuppressTarget::Device(0x2222));
        assert!(!should_neutralize_entry(target, 0x1111), "P1's pad must stay live");
        assert!(should_neutralize_entry(target, 0x2222), "P2's pad must be neutralized");
        assert!(!should_neutralize_entry(SuppressTarget::None, 0x2222));
        assert!(should_neutralize_entry(SuppressTarget::AllUser0, 0x1111));
    }

    #[test]
    fn suppress_target_handles_game_user_and_xinput() {
        let devs1 = [(0x3000, Make::Xbox)];
        let devs2 = [(0x3000, Make::Xbox), (0x4000, Make::PlayStation)];
        // GameUser(1..=3) is already separate from User 0 -> None.
        assert_eq!(
            resolve_suppress_target(true, true, false, false, Some(Source::GameUser(1)), &devs2, Some(&[0x3000]), 2),
            SuppressTarget::None,
        );
        // K&M + 1 Pad via XInput(0): AllUser0 regardless of whether gi_devices has scanned yet.
        assert_eq!(
            resolve_suppress_target(true, true, false, false, Some(Source::XInput(0)), &devs1, Some(&[0x3000]), 1),
            SuppressTarget::AllUser0,
        );
        assert_eq!(
            resolve_suppress_target(true, true, false, false, Some(Source::XInput(0)), &[], Some(&[0x5000]), 1),
            SuppressTarget::AllUser0,
        );
        assert_eq!(
            resolve_suppress_target(true, true, false, false, Some(Source::XInput(0)), &[], None, 1),
            SuppressTarget::AllUser0,
        );
        // 2-controller setup with XInput(1) -> does NOT blindly silence User 0.
        assert_eq!(
            resolve_suppress_target(true, true, false, false, Some(Source::XInput(1)), &devs2, Some(&[0x3000, 0x4000]), 2),
            SuppressTarget::None,
        );
    }
}
