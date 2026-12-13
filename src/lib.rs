//! Couch Co-op (`viper_couch_coop`) for GTA VI (VIper):
//! San Andreas-style shared-screen 2-player local co-op!
//!
//! - **Player 1** controls the active protagonist (Jason or Lucia) using primary controls.
//! - **Player 2** controls the partner protagonist (or companion ped) using a 2nd controller of
//!   any kind (GameInput devices, the game's own pads, XInput; see `pads`) or optional 2nd-player
//!   keyboard keys (`I/J/K/L`, `Right Shift`, `U`, `O`, `H`, `P`, `Right Ctrl`).
//! - **San Andreas-Style Dynamic Shared Camera**: smoothly frames the midpoint between P1 and
//!   P2 when separated on foot, pulling back proportionally to their distance, and seamlessly
//!   blends back to GTA VI's native gameplay camera when close together, aiming, or riding in
//!   the same vehicle.
//!
//! ## Default Hotkeys (rebindable in VIper Launcher → Key Bindings or `mods/viper_couch_coop.toml`)
//! - **Mod Menu**: auto-assigned free `F5`–`F12` key by VIper Launcher
//! - **`toggle_coop`** (`Alt+C`): Start / Stop Couch Co-op (auto-seeded into `[keys]`)
//! - **Controller #2 `Start` button**: Drop-in / drop-out on the fly!

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use viper::camera::{look_at, Camera, CameraView};
use viper::commands::Args;
use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::pad::{
    BTN_A, BTN_B, BTN_BACK, BTN_LB, BTN_LEFT_THUMB, BTN_RB, BTN_RIGHT_THUMB, BTN_START, BTN_X,
    BTN_Y,
};
use viper::ped_state::{DamageType, DeathState};
use viper::{
    Blip, BlipType, Flow, Gait, Game, GunTask, Key, Mod, Model, Ped, RelationshipGroup, Result, Rotation,
    DrivingStyle, ScriptHandle, Seat, Task, TaskId, TaskKind, Vec3, Vehicle, Weapon,
};
use viper_rt::bus;
use viper_rt::command as raw_cmd;
use viper_rt::config::Config;
use viper_rt::keys::{read_game_keyboard, KeyState, KeyTable};
use viper_rt::layout::game as g_layout;
use viper_rt::math;
use viper_rt::sys;
use viper_rt::win32::{self, XInputGamepad};

mod melee;
mod pads;
mod police;
mod reticle;
use pads::{pick_auto, Claim, HookInstall, Pads, Source, SuppressTarget};
use police::{Crime, PoliceModels};
use reticle::{Mark, Reticle};

viper::register!(register);

const MOD_VERSION: &str = env!("CARGO_PKG_VERSION");

// Verified GTA VI 1.0.2.1 protagonist model hashes & secondary player ped native.
const JASON_MODEL: Model = Model::from_hash(0xFBF1_DAE4_1545_B75D);
const LUCIA_MODEL: Model = Model::from_hash(0x6B13_B6B4_3F95_9856);
const NATIVE_VI_GET_SECONDARY_PLAYER_PED: u64 = 0xDA47_D31E_9BE2_9968;

// Default `[keys]` entry seeded into `mods/viper_couch_coop.toml`.
const DEFAULT_KEY_TOGGLE_COOP: &str = "Alt+C";

// Virtual-key codes for optional 2nd-player keyboard controls.
const VK_RSHIFT: usize = 0xA1;
const VK_RCONTROL: usize = 0xA3;

// XInput deadzones & thresholds (Microsoft XInput standard constants).
const LEFT_STICK_DEADZONE: i16 = 7_849;
const RIGHT_STICK_DEADZONE: i16 = 8_689;
const TRIGGER_THRESHOLD: u8 = 30;

// Full-auto firing pattern hash (`FIRING_PATTERN_FULL_AUTO`).
const FIRING_PATTERN_FULL_AUTO: u32 = 0xC6EE_6B4C;

// Tick & timing constants. The control tick runs on every VIper hook call (the scheduler's
// fastest rate), so Player 2's stick is read and applied as often as the game lets a mod run.
const TICK_MS: u64 = 1;

// Player 2 movement orders. A go-to order is kept running while the stick points the same way
// (re-giving it every few frames restarts the path request and the start animation, which made
// P2 stutter and stand still between orders); it is replaced only when the direction or gait
// changes, when P2 gets close to the point, or when something else took the ped over.
const MOVE_LOOKAHEAD_M: f32 = 12.0;
const MOVE_REISSUE_LEFT_M: f32 = 5.0;
const MOVE_REISSUE_ANGLE_RAD: f32 = 0.21; // ~12 degrees
const MOVE_REFRESH_MS: u64 = 1_500;
const IDLE_REASSERT_MS: u64 = 300;

// Aim and fire on foot: LT/RT hold a gun task on Player 2 through VIper's `Ped::aim_at` (which
// gives it directly and never re-gives one that didn't start); RT fires a round through
// `Ped::fire_round_at` every FIRE_REISSUE_MS. From a vehicle (drive-by) the plain shoot order is
// kept.
const FIRE_ORDER_MS: u32 = 250;
const FIRE_REISSUE_MS: u64 = 180;
const AIM_DISTANCE_M: f32 = 25.0;

// Melee: a short fight order against the ped in front, then control comes back to the stick.
const MELEE_WINDOW_MS: u64 = 1_800;
/// When to check that the game's melee task started (else a fight order takes over).
const MELEE_CHECK_MS: u64 = 450;
const MELEE_STICK_CANCEL_MS: u64 = 350;
const MELEE_CONE_MIN_DOT: f32 = 0.35;

// Player 2 driving their own vehicle: RT drives towards a point ahead, steered by the left stick;
// letting go of RT stops. The order is re-given when the steering changes or now and then.
const DRIVE_AHEAD_M: f32 = 30.0;
const DRIVE_MAX_STEER_RAD: f32 = 0.9;
const DRIVE_MIN_SPEED: f32 = 6.0;
const DRIVE_MAX_SPEED: f32 = 38.0;
const DRIVE_REISSUE_MS: u64 = 600;
const DRIVE_STEER_STEP: f32 = 0.15;

// A pad that stops answering for this long counts as gone (a wireless pad drops single reads).
const PAD_LOST_GRACE_MS: u64 = 600;

// Off-by-default test hook (`[mod] p2_test_input = true`): `mods\viper_couch_coop.p2pad` holds
// the virtual Player 2 pad (see `parse_test_pad`), re-read this often.
const TEST_PAD_READ_MS: u64 = 100;
const TEST_DIAG_MS: u64 = 500;
const MENU_REFRESH_MS: u64 = 350;
const SPAWN_RETRY_MS: u64 = 400;
const VEHICLE_BOARD_TIMEOUT_MS: u32 = 15_000;
const FRIENDLY_FIRE_WINDOW_MS: u32 = 300;
const CROUCH_DURATION_MS: i32 = 1_400;

// Shared camera tuning constants.
const CAM_ENGAGE_SEP_M: f32 = 4.5;
const CAM_DISENGAGE_SEP_M: f32 = 3.2;
const CAM_MIN_PULLBACK_M: f32 = 6.0;
const CAM_MAX_PULLBACK_M: f32 = 28.0;
const CAM_MIN_HEIGHT_M: f32 = 2.2;
const CAM_MAX_HEIGHT_M: f32 = 13.0;
const CAM_BASE_FOV: f32 = 54.0;
const CAM_MAX_FOV: f32 = 68.0;
const CAM_BLEND_IN_MS: u32 = 400;
const CAM_BLEND_OUT_MS: u32 = 450;

// P2 aim/movement constants.
const AIM_YAW_RATE_RAD_S: f32 = 2.6;
const AIM_PITCH_RATE_RAD_S: f32 = 1.6;
const AIM_PITCH_LIMIT_RAD: f32 = 0.6;
const AIM_ASSIST_RADIUS_M: f32 = 35.0;
const AIM_ASSIST_MIN_DOT: f32 = 0.55; // ~56 deg half-cone
const MELEE_STRIKE_RADIUS_M: f32 = 3.2;
const P2_AMMO_GRANT: u32 = 400;

// Tether distance presets (metres).
const TETHER_PRESETS_M: [f32; 3] = [25.0, 40.0, 60.0];
const DEFAULT_TETHER_IDX: usize = 1; // 40m

// Menu layout constants.
const PAGE_MAIN: u32 = 0;
const ROW_COOP_ACTIVE: usize = 0;
const ROW_P2_INPUT: usize = 1;
const ROW_BLOCK_P2_FROM_P1: usize = 2;
const ROW_CAMERA_MODE: usize = 3;
const ROW_HEALTH_MODE: usize = 4;
const ROW_FRIENDLY_FIRE: usize = 5;
const ROW_AUTO_BOARD: usize = 6;
const ROW_TETHER_DIST: usize = 7;
const ROW_CYCLE_WEAPON: usize = 8;
const ROW_TELEPORT_P2: usize = 9;
const ROW_STATUS: usize = 10;

// ---------------------------------------------------------------------------
// Configuration Enums
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum P2InputMode {
    /// The first controller that isn't Player 1's (any kind, see `pads`).
    Auto,
    /// One device, whatever Player 1 does.
    Device(Source),
    Keyboard,
}

impl P2InputMode {
    /// Menu order: Auto, the GameInput controllers, XInput 1-4, the game's player 2-4 pads, keys.
    const ALL: [Self; 13] = [
        Self::Auto,
        Self::Device(Source::GameInput(0)),
        Self::Device(Source::GameInput(1)),
        Self::Device(Source::GameInput(2)),
        Self::Device(Source::GameInput(3)),
        Self::Device(Source::XInput(0)),
        Self::Device(Source::XInput(1)),
        Self::Device(Source::XInput(2)),
        Self::Device(Source::XInput(3)),
        Self::Device(Source::GameUser(1)),
        Self::Device(Source::GameUser(2)),
        Self::Device(Source::GameUser(3)),
        Self::Keyboard,
    ];

    /// Stored index (0-4 are the 0.1.x values: Auto, XInput 2, 3, 4, Keyboard).
    fn from_idx(i: i64) -> Self {
        match i {
            1..=3 => Self::Device(Source::XInput(i as u8)),
            4 => Self::Keyboard,
            5..=8 => Self::Device(Source::GameInput((i - 5) as u8)),
            9 => Self::Device(Source::XInput(0)),
            10..=12 => Self::Device(Source::GameUser((i - 9) as u8)),
            _ => Self::Auto,
        }
    }

    fn as_idx(self) -> i64 {
        match self {
            Self::Auto => 0,
            Self::Device(Source::XInput(0)) => 9,
            Self::Device(Source::XInput(i)) => i as i64,
            Self::Keyboard => 4,
            Self::Device(Source::GameInput(i)) => 5 + i as i64,
            Self::Device(Source::GameUser(u)) => 9 + u as i64,
        }
    }

    #[cfg(test)]
    fn next(self) -> Self {
        let at = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }

    /// Available `P2 Input` options in menu order: `Auto`, only currently connected controllers
    /// (plus `current` if it was a manually saved disconnected slot so cycling moves off it cleanly),
    /// and `Keyboard (IJKL)`.
    fn available_modes(current: Self, connected: &[Source]) -> Vec<Self> {
        let mut out = Vec::new();
        out.push(Self::Auto);
        for &m in &Self::ALL {
            if let Self::Device(src) = m {
                if connected.contains(&src) || m == current {
                    out.push(m);
                }
            }
        }
        out.push(Self::Keyboard);
        out
    }

    /// Cycles through connected input modes only (skipping disconnected controller slots).
    fn next_connected(self, connected: &[Source]) -> Self {
        let modes = Self::available_modes(self, connected);
        let at = modes.iter().position(|&m| m == self).unwrap_or(0);
        modes[(at + 1) % modes.len()]
    }

    fn label(self, pads: &Pads) -> String {
        match self {
            Self::Auto => String::from("Auto (2nd pad, or only pad for K&M)"),
            Self::Device(s) => s.label(pads.make_of(s)),
            Self::Keyboard => String::from("Keyboard (IJKL)"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraMode {
    DynamicShared,
    FollowP1,
}

impl CameraMode {
    fn from_idx(i: i64) -> Self {
        match i {
            1 => Self::FollowP1,
            _ => Self::DynamicShared,
        }
    }

    fn as_idx(self) -> i64 {
        match self {
            Self::DynamicShared => 0,
            Self::FollowP1 => 1,
        }
    }

    fn toggle(self) -> Self {
        match self {
            Self::DynamicShared => Self::FollowP1,
            Self::FollowP1 => Self::DynamicShared,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::DynamicShared => "Dynamic Shared (SA)",
            Self::FollowP1 => "Follow P1 (Tether)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HealthMode {
    AutoRevive,
    Invincible,
    Normal,
}

impl HealthMode {
    fn from_idx(i: i64) -> Self {
        match i {
            1 => Self::Invincible,
            2 => Self::Normal,
            _ => Self::AutoRevive,
        }
    }

    fn as_idx(self) -> i64 {
        match self {
            Self::AutoRevive => 0,
            Self::Invincible => 1,
            Self::Normal => 2,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::AutoRevive => Self::Invincible,
            Self::Invincible => Self::Normal,
            Self::Normal => Self::AutoRevive,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::AutoRevive => "Auto-Revive",
            Self::Invincible => "Invincible",
            Self::Normal => "Normal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WeaponSlot {
    Pistol,
    Smg,
    Rifle,
    Shotgun,
    Unarmed,
}

impl WeaponSlot {
    fn next(self) -> Self {
        match self {
            Self::Pistol => Self::Smg,
            Self::Smg => Self::Rifle,
            Self::Rifle => Self::Shotgun,
            Self::Shotgun => Self::Unarmed,
            Self::Unarmed => Self::Pistol,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Pistol => "Pistol",
            Self::Smg => "SMG",
            Self::Rifle => "Assault Rifle",
            Self::Shotgun => "Shotgun",
            Self::Unarmed => "Unarmed",
        }
    }

    fn group_keywords(self) -> &'static [&'static str] {
        match self {
            Self::Pistol => &["pistol", "handgun"],
            Self::Smg => &["smg", "submachine", "machine pistol"],
            Self::Rifle => &["rifle", "carbine", "assault"],
            Self::Shotgun => &["shotgun"],
            Self::Unarmed => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum P2Identity {
    Lucia,
    Jason,
    Companion,
}

impl P2Identity {
    fn name(self) -> &'static str {
        match self {
            Self::Lucia => "Lucia",
            Self::Jason => "Jason",
            Self::Companion => "Partner",
        }
    }
}

// ---------------------------------------------------------------------------
// Pure Input & Math Helpers (host unit-tested)
// ---------------------------------------------------------------------------

/// Normalized Player 2 input snapshot produced from either XInput or IJKL keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct P2Controls {
    connected: bool,
    /// The device the input came from (`None`: keyboard or the test pad).
    source: Option<Source>,
    /// Left stick / IJKL movement: `x` right (-1..1), `y` forward (-1..1).
    move_x: f32,
    move_y: f32,
    /// Right stick aim: `x` right (-1..1), `y` up (-1..1).
    aim_x: f32,
    aim_y: f32,
    /// Triggers (0..1).
    lt: f32,
    rt: f32,
    /// Held actions.
    sprint_held: bool,
    /// Raw digital button mask for edge detection.
    edge_bits: u16,
}

// Unified edge-detection bitmask (works for both XInput and Keyboard P2).
const EDGE_START: u16 = 0x0001;
const EDGE_VEHICLE: u16 = 0x0002;
const EDGE_CYCLE_WEAPON: u16 = 0x0004;
const EDGE_REGROUP: u16 = 0x0008;
const EDGE_CROUCH_MELEE: u16 = 0x0010;

/// Tracks rising edges of digital buttons across frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EdgeTracker {
    prev_bits: u16,
}

impl EdgeTracker {
    /// Returns the bitmask of buttons that transitioned from `0` -> `1` on this tick.
    fn update(&mut self, current_bits: u16) -> u16 {
        let rising = current_bits & !self.prev_bits;
        self.prev_bits = current_bits;
        rising
    }

    fn reset(&mut self) {
        self.prev_bits = 0;
    }
}

/// Applies radial deadzone to a signed 16-bit stick axis pair and rescales smoothly to `[-1, 1]`.
fn apply_stick_deadzone(raw_x: i16, raw_y: i16, deadzone: i16) -> (f32, f32) {
    let fx = (raw_x as f32 / 32767.0).clamp(-1.0, 1.0);
    let fy = (raw_y as f32 / 32767.0).clamp(-1.0, 1.0);
    let dz = (deadzone as f32 / 32767.0).clamp(0.0, 0.95);
    let mag = Vec3::new(fx, fy, 0.0).length();
    if mag <= dz || !mag.is_finite() {
        return (0.0, 0.0);
    }
    let rescaled = ((mag - dz) / (1.0 - dz)).clamp(0.0, 1.0);
    let scale = rescaled / mag;
    (fx * scale, fy * scale)
}

/// Normalizes an XInput trigger byte (`0..=255`) with deadzone `threshold`.
fn normalize_trigger(raw: u8, threshold: u8) -> f32 {
    if raw <= threshold {
        return 0.0;
    }
    let span = (255u16.saturating_sub(threshold as u16)).max(1) as f32;
    ((raw - threshold) as f32 / span).clamp(0.0, 1.0)
}

/// Converts an XInput-style pad snapshot (from any source) into normalized [`P2Controls`].
fn controls_from_pad(pad: &XInputGamepad, source: Option<Source>) -> P2Controls {
    let (move_x, move_y) = apply_stick_deadzone(pad.thumb_lx, pad.thumb_ly, LEFT_STICK_DEADZONE);
    let (aim_x, aim_y) = apply_stick_deadzone(pad.thumb_rx, pad.thumb_ry, RIGHT_STICK_DEADZONE);
    let lt = normalize_trigger(pad.left_trigger, TRIGGER_THRESHOLD);
    let rt = normalize_trigger(pad.right_trigger, TRIGGER_THRESHOLD);
    let sprint_held = (pad.buttons & (BTN_A | BTN_LEFT_THUMB)) != 0;

    let mut edge_bits = 0u16;
    if (pad.buttons & BTN_START) != 0 {
        edge_bits |= EDGE_START;
    }
    if (pad.buttons & BTN_Y) != 0 {
        edge_bits |= EDGE_VEHICLE;
    }
    if (pad.buttons & BTN_RB) != 0 {
        edge_bits |= EDGE_CYCLE_WEAPON;
    }
    if (pad.buttons & BTN_LB) != 0 {
        edge_bits |= EDGE_REGROUP;
    }
    if (pad.buttons & BTN_B) != 0 {
        edge_bits |= EDGE_CROUCH_MELEE;
    }

    P2Controls {
        connected: true,
        source,
        move_x,
        move_y,
        aim_x,
        aim_y,
        lt,
        rt,
        sprint_held,
        edge_bits,
    }
}

/// Converts a game keyboard snapshot into [`P2Controls`] for Keyboard (IJKL) mode.
fn controls_from_keyboard(kb: &KeyTable) -> P2Controls {
    let up = kb.is_down(Key::I);
    let down = kb.is_down(Key::K);
    let left = kb.is_down(Key::J);
    let right = kb.is_down(Key::L);

    let mut mx = (if right { 1.0 } else { 0.0 }) - (if left { 1.0 } else { 0.0 });
    let mut my = (if up { 1.0 } else { 0.0 }) - (if down { 1.0 } else { 0.0 });
    let len = Vec3::new(mx, my, 0.0).length();
    if len > 1.0 {
        mx /= len;
        my /= len;
    }

    let rshift = (kb.0[VK_RSHIFT] & g_layout::KEY_DOWN) != 0;
    let rctrl = (kb.0[VK_RCONTROL] & g_layout::KEY_DOWN) != 0;
    let shoot = kb.is_down(Key::O);

    let mut edge_bits = 0u16;
    if kb.is_down(Key::U) {
        edge_bits |= EDGE_VEHICLE;
    }
    if kb.is_down(Key::P) {
        edge_bits |= EDGE_CYCLE_WEAPON;
    }
    if kb.is_down(Key::H) {
        edge_bits |= EDGE_REGROUP;
    }
    if rctrl {
        edge_bits |= EDGE_CROUCH_MELEE;
    }

    P2Controls {
        connected: true,
        source: None,
        move_x: mx,
        move_y: my,
        aim_x: 0.0,
        aim_y: 0.0,
        lt: 0.0,
        rt: if shoot { 1.0 } else { 0.0 },
        sprint_held: rshift,
        edge_bits,
    }
}

/// Parses the test hook's virtual pad: whitespace-separated `lx=`, `ly=`, `rx=`, `ry=` (-1..1),
/// `lt=`, `rt=` (0..1) and button names (`a b x y lb rb start back ls rs`). Unknown tokens are
/// ignored. The result goes through the same mapping as a real XInput pad.
fn parse_test_pad(text: &str) -> XInputGamepad {
    let mut pad = XInputGamepad::default();
    let axis = |v: &str| -> i16 { (v.trim().parse::<f32>().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) as i16 };
    let trig = |v: &str| -> u8 { (v.trim().parse::<f32>().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0) as u8 };
    for tok in text.split_whitespace() {
        let tok = tok.to_ascii_lowercase();
        if let Some((k, v)) = tok.split_once('=') {
            match k {
                "lx" => pad.thumb_lx = axis(v),
                "ly" => pad.thumb_ly = axis(v),
                "rx" => pad.thumb_rx = axis(v),
                "ry" => pad.thumb_ry = axis(v),
                "lt" => pad.left_trigger = trig(v),
                "rt" => pad.right_trigger = trig(v),
                _ => {}
            }
            continue;
        }
        pad.buttons |= match tok.as_str() {
            "a" => BTN_A,
            "b" => BTN_B,
            "x" => BTN_X,
            "y" => BTN_Y,
            "lb" => BTN_LB,
            "rb" => BTN_RB,
            "start" => BTN_START,
            "back" => BTN_BACK,
            "ls" => BTN_LEFT_THUMB,
            "rs" => BTN_RIGHT_THUMB,
            _ => 0,
        };
    }
    pad
}

/// Whether a running go-to order must be replaced: none yet, the game dropped it, the gait or
/// direction changed, P2 is close to its point, or it is old.
fn move_order_stale(
    prev: Option<&MoveOrder>,
    heading: f32,
    gait: Gait,
    p2_pos: Vec3,
    task_running: bool,
    now_ms: u64,
) -> bool {
    let Some(prev) = prev else { return true };
    if !task_running || prev.gait != gait {
        return true;
    }
    if math::wrap_angle(heading - prev.heading).abs() > MOVE_REISSUE_ANGLE_RAD {
        return true;
    }
    let flat = Vec3::new(prev.target.x - p2_pos.x, prev.target.y - p2_pos.y, 0.0);
    flat.length() < MOVE_REISSUE_LEFT_M || now_ms.saturating_sub(prev.at_ms) >= MOVE_REFRESH_MS
}

/// The go-to order Player 2's ped is running.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MoveOrder {
    heading: f32,
    gait: Gait,
    target: Vec3,
    at_ms: u64,
}

/// Converts camera-relative stick input `(stick_x, stick_y)` and `camera_yaw` (radians, RAGE
/// convention: 0 = +Y north, CCW positive) into a world-space horizontal movement vector, heading,
/// and movement [`Gait`].
///
/// Returns `None` when stick magnitude is zero.
fn stick_to_world_move(
    stick_x: f32,
    stick_y: f32,
    camera_yaw: f32,
    sprint_held: bool,
) -> Option<(Vec3, f32, Gait)> {
    let mag = Vec3::new(stick_x, stick_y, 0.0).length().clamp(0.0, 1.0);
    if mag < 0.05 || !camera_yaw.is_finite() {
        return None;
    }
    let [right, fwd, _] = math::basis(camera_yaw);
    let raw_dir = right * stick_x + fwd * stick_y;
    let len = raw_dir.length();
    if len < 1e-5 {
        return None;
    }
    let unit_dir = raw_dir * (1.0 / len);
    let world_heading = math::heading_of(unit_dir);
    let gait = if sprint_held || mag >= 0.88 {
        Gait::Sprint
    } else if mag >= 0.45 {
        Gait::Run
    } else {
        Gait::Walk
    };
    Some((unit_dir * mag, world_heading, gait))
}

/// Output of the San Andreas-style shared-screen dynamic camera solver.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SharedCameraFrame {
    position: Vec3,
    target: Vec3,
    rotation: Rotation,
    fov: f32,
    separation: f32,
}

/// Computes the desired San Andreas-style shared-screen camera position, look target, rotation,
/// and FOV that frames both `p1_pos` and `p2_pos`, smoothly interpolated from the previous frame.
fn compute_shared_camera(
    p1_pos: Vec3,
    p2_pos: Vec3,
    cam_yaw: f32,
    prev_pos: Option<Vec3>,
    prev_target: Option<Vec3>,
    dt_s: f32,
) -> SharedCameraFrame {
    let mid = (p1_pos + p2_pos) * 0.5 + Vec3::new(0.0, 0.0, 1.15);
    let sep = p1_pos.distance(p2_pos);

    let pullback = (5.5 + sep * 0.85).clamp(CAM_MIN_PULLBACK_M, CAM_MAX_PULLBACK_M);
    let height = (2.2 + sep * 0.35).clamp(CAM_MIN_HEIGHT_M, CAM_MAX_HEIGHT_M);
    let fov = (CAM_BASE_FOV + (sep - CAM_ENGAGE_SEP_M).max(0.0) * 0.45)
        .clamp(CAM_BASE_FOV, CAM_MAX_FOV);

    let fwd = math::forward(cam_yaw);
    let desired_pos = mid - fwd * pullback + Vec3::new(0.0, 0.0, height);

    let alpha = (dt_s * 6.0).clamp(0.05, 0.45);
    let pos = match prev_pos {
        Some(p) if p.is_finite() => p + (desired_pos - p) * alpha,
        _ => desired_pos,
    };
    let target = match prev_target {
        Some(t) if t.is_finite() => t + (mid - t) * alpha,
        _ => mid,
    };
    let rotation = look_at(pos, target);

    SharedCameraFrame {
        position: pos,
        target,
        rotation,
        fov,
        separation: sep,
    }
}

/// Hysteresis check for whether the dynamic shared camera should be active.
fn should_shared_cam_be_active(
    mode: CameraMode,
    was_active: bool,
    separation_m: f32,
    same_vehicle: bool,
    p1_aiming: bool,
    menu_open: bool,
) -> bool {
    if mode != CameraMode::DynamicShared || same_vehicle || p1_aiming || menu_open {
        return false;
    }
    if was_active {
        separation_m >= CAM_DISENGAGE_SEP_M
    } else {
        separation_m >= CAM_ENGAGE_SEP_M
    }
}

/// Evaluates whether Player 2 has exceeded the tether leash distance and computes a safe
/// regroup position behind Player 1.
fn evaluate_tether_regroup(
    p1_pos: Vec3,
    p1_heading: f32,
    p2_pos: Vec3,
    max_tether_m: f32,
) -> Option<Vec3> {
    if !p1_pos.is_finite() || !p2_pos.is_finite() || !max_tether_m.is_finite() {
        return None;
    }
    if p1_pos.distance(p2_pos) <= max_tether_m {
        return None;
    }
    Some(p1_pos - math::forward(p1_heading) * 2.5)
}

// ---------------------------------------------------------------------------
// VIper Launcher Key Bindings TOML Seeding
// ---------------------------------------------------------------------------

/// Seeds `[keys] toggle_coop = "Alt+C"` into `mods/viper_couch_coop.toml` without overwriting
/// existing user bindings.
fn seed_missing_keybindings_toml(existing: &str) -> Option<String> {
    let (mut cfg, _) = Config::parse(existing);
    if cfg.get("keys.toggle_coop").is_some() {
        return None;
    }
    cfg.set("keys.toggle_coop", DEFAULT_KEY_TOGGLE_COOP);
    Some(cfg.to_toml())
}

/// Reads `[mod] block_p2_from_p1` from a `mods/viper_couch_coop.toml` snapshot.
fn parse_block_p2_from_toml(text: &str) -> Option<bool> {
    let (cfg, _) = Config::parse(text);
    cfg.get_bool("mod.block_p2_from_p1").and_then(|r| r.ok())
}

/// Updates `[mod] block_p2_from_p1` in `mods/viper_couch_coop.toml`, preserving existing `[keys]`
/// and other `[mod]` settings.
fn write_block_p2_to_toml(existing: &str, enabled: bool) -> String {
    let (mut cfg, _) = Config::parse(existing);
    cfg.set("mod.block_p2_from_p1", if enabled { "true" } else { "false" });
    cfg.to_toml()
}

/// Combines `[mod] block_p2_from_p1` (TOML) and `couch_coop.block_p2_from_p1` (store).
/// An explicit TOML setting takes priority so power-user edits work; otherwise the saved store
/// value is used (default `false`).
fn resolve_block_p2_setting(toml_value: Option<bool>, store_value: Option<bool>) -> bool {
    toml_value.or(store_value).unwrap_or(false)
}

/// Determines the effective controller `Source` owned by Player 2 for P1-suppression matching,
/// preserving the sticky/claimed device across single dropped wireless reads so suppression never
/// flickers.
fn effective_p2_source(
    mode: P2InputMode,
    live_source: Option<Source>,
    sticky_source: Option<Source>,
    claimed: Option<Source>,
) -> Option<Source> {
    match mode {
        P2InputMode::Keyboard => None,
        P2InputMode::Device(src) => Some(src),
        P2InputMode::Auto => live_source.or(claimed).or(sticky_source),
    }
}

fn read_block_p2_in_dir(base_dir: &[u16]) -> Option<bool> {
    if base_dir.is_empty() {
        return None;
    }
    let toml_path = sys::WidePath::join(&[base_dir], "mods\\viper_couch_coop.toml");
    let bytes = sys::read_file(&toml_path, 64 * 1024)?;
    let text = core::str::from_utf8(&bytes).ok()?;
    parse_block_p2_from_toml(text)
}

fn read_block_p2_toml() -> Option<bool> {
    let dir = sys::exe_dir();
    if dir.is_empty() {
        return None;
    }
    if let Some(v) = read_block_p2_in_dir(&dir) {
        return Some(v);
    }
    let parent = parent_wide_dir(&dir)?;
    let parent_dll = sys::WidePath::join(&[&parent], "mods\\viper_couch_coop.dll");
    sys::file_attributes(&parent_dll)?;
    read_block_p2_in_dir(&parent)
}

fn save_block_p2_in_dir(base_dir: &[u16], enabled: bool) {
    if base_dir.is_empty() {
        return;
    }
    let mods_dir = sys::WidePath::join(&[base_dir], "mods");
    if sys::file_attributes(&mods_dir).is_none() {
        return;
    }
    let toml_path = sys::WidePath::join(&[base_dir], "mods\\viper_couch_coop.toml");
    let existing = sys::read_file(&toml_path, 64 * 1024)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default();
    let updated = write_block_p2_to_toml(&existing, enabled);
    let _ = sys::write_file_atomic(&toml_path, updated.as_bytes());
}

fn save_block_p2_toml(enabled: bool) {
    let dir = sys::exe_dir();
    if dir.is_empty() {
        return;
    }
    save_block_p2_in_dir(&dir, enabled);
    if let Some(parent) = parent_wide_dir(&dir) {
        let parent_dll = sys::WidePath::join(&[&parent], "mods\\viper_couch_coop.dll");
        if sys::file_attributes(&parent_dll).is_some() {
            save_block_p2_in_dir(&parent, enabled);
        }
    }
}

fn parent_wide_dir(dir: &[u16]) -> Option<Vec<u16>> {
    let mut len = dir.len();
    while len > 0 && (dir[len - 1] == b'\\' as u16 || dir[len - 1] == b'/' as u16) {
        len -= 1;
    }
    if len == 0 {
        return None;
    }
    let cut = dir[..len]
        .iter()
        .rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)?;
    Some(dir[..=cut].to_vec())
}

fn seed_keybindings_in_dir(base_dir: &[u16]) {
    if base_dir.is_empty() {
        return;
    }
    let mods_dir = sys::WidePath::join(&[base_dir], "mods");
    if sys::file_attributes(&mods_dir).is_none() {
        return;
    }
    let toml_path = sys::WidePath::join(&[base_dir], "mods\\viper_couch_coop.toml");
    let existing = sys::read_file(&toml_path, 64 * 1024)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default();
    if let Some(updated) = seed_missing_keybindings_toml(&existing) {
        let _ = sys::write_file_atomic(&toml_path, updated.as_bytes());
    }
}

fn ensure_launcher_keybindings_seeded() {
    let dir = sys::exe_dir();
    if dir.is_empty() {
        return;
    }
    seed_keybindings_in_dir(&dir);
    if let Some(parent) = parent_wide_dir(&dir) {
        let parent_dll = sys::WidePath::join(&[&parent], "mods\\viper_couch_coop.dll");
        if sys::file_attributes(&parent_dll).is_some() {
            seed_keybindings_in_dir(&parent);
        }
    }
}

// ---------------------------------------------------------------------------
// Live Co-op State & Engine Helpers
// ---------------------------------------------------------------------------

struct State {
    active: bool,
    input_mode: P2InputMode,
    block_p2_from_p1: bool,
    toml_block_p2_from_p1: Option<bool>,
    last_p1_block_target: SuppressTarget,
    camera_mode: CameraMode,
    health_mode: HealthMode,
    friendly_fire: bool,
    auto_board: bool,
    tether_idx: usize,
    weapon_slot: WeaponSlot,

    p2_handle: Option<ScriptHandle>,
    p2_identity: P2Identity,
    p2_spawned_by_us: bool,
    p2_blip: Option<Blip>,
    p2_aim_yaw: f32,
    p2_aim_pitch: f32,
    p2_last_health: Option<i32>,
    p2_last_p1_fired_ms: u32,
    p2_applied_proofs: bool,

    shared_cam: Option<Camera>,
    shared_cam_active: bool,
    shared_cam_pos: Option<Vec3>,
    shared_cam_target: Option<Vec3>,
    shared_cam_yaw: f32,

    edges: EdgeTracker,
    last_tick_ms: u64,
    last_spawn_try_ms: u64,
    last_menu_refresh_ms: u64,
    last_p2_connected: bool,
    last_p2_source: Option<Source>,
    last_distance_m: f32,
    tick_task: Option<TaskId>,

    /// Every pad source (GameInput devices, the game's users, XInput).
    pads: Pads,
    /// Currently connected controller sources (used to skip disconnected slots in `P2 Input`).
    connected_sources: Vec<Source>,
    /// Auto mode: the device Player 2's pad answered on, and when it last answered.
    pad_source: Option<Source>,
    pad_seen_ms: u64,
    /// Auto mode: a pad Player 2 claimed by holding Back, when Auto couldn't tell the pads apart.
    claimed: Option<Source>,
    claim: Claim,
    /// Auto mode had two or more controllers and none it could give Player 2.
    auto_ambiguous: bool,
    pad_scan_ms: u64,
    pad_pick_ms: u64,
    /// Off-by-default test hook (`[mod] p2_test_input`): the virtual pad from the `.p2pad` file.
    test_input: bool,
    test_pad: Option<XInputGamepad>,
    test_pad_read_ms: u64,
    test_diag_ms: u64,
    ticks: u32,

    /// What Player 2's ped is doing for the pad.
    move_order: Option<MoveOrder>,
    idle_check_ms: u64,
    fire_ms: u64,
    melee_started_ms: u64,
    melee_until_ms: u64,
    melee_rearm: bool,
    /// The running melee is the game's own melee task (else a short fight order), and when to
    /// check that it started.
    melee_direct: bool,
    melee_check_ms: u64,
    melee_target: Option<ScriptHandle>,
    /// What the direct melee command did the first time (logged once).
    melee_logged: bool,
    fire_orders: u32,
    /// Player 2's last shot (game clock), for the police.
    p2_last_shot: u32,
    police: PoliceModels,
    police_engage_ms: u64,
    /// When P2's empty hands were last given the selected weapon again.
    rearm_ms: u64,
    reticle: Reticle,
    /// Player 2 holds a gun task (LT/RT on foot); dropped with `stop_aiming` on release.
    gun_held: bool,
    /// The last `aim_at`/`fire_at` answer, for the diag line.
    gun_state: &'static str,
    /// When Player 2's left stick went idle (auto-boarding waits for it).
    stick_idle_since_ms: u64,
    /// Player 2 driving: last order's time and steering, and whether it is under way.
    drive_ms: u64,
    drive_steer: f32,
    drive_going: bool,
}

impl State {
    fn new() -> Self {
        Self {
            active: false,
            input_mode: P2InputMode::Auto,
            block_p2_from_p1: false,
            toml_block_p2_from_p1: None,
            last_p1_block_target: SuppressTarget::None,
            camera_mode: CameraMode::DynamicShared,
            health_mode: HealthMode::AutoRevive,
            friendly_fire: false,
            auto_board: true,
            tether_idx: DEFAULT_TETHER_IDX,
            weapon_slot: WeaponSlot::Pistol,

            p2_handle: None,
            p2_identity: P2Identity::Companion,
            p2_spawned_by_us: false,
            p2_blip: None,
            p2_aim_yaw: 0.0,
            p2_aim_pitch: 0.0,
            p2_last_health: None,
            p2_last_p1_fired_ms: 0,
            p2_applied_proofs: false,

            shared_cam: None,
            shared_cam_active: false,
            shared_cam_pos: None,
            shared_cam_target: None,
            shared_cam_yaw: 0.0,

            edges: EdgeTracker::default(),
            last_tick_ms: 0,
            last_spawn_try_ms: 0,
            last_menu_refresh_ms: 0,
            last_p2_connected: false,
            last_p2_source: None,
            last_distance_m: 0.0,
            tick_task: None,

            pads: Pads::new(),
            connected_sources: Vec::new(),
            pad_source: None,
            pad_seen_ms: 0,
            claimed: None,
            claim: Claim::default(),
            auto_ambiguous: false,
            pad_scan_ms: 0,
            pad_pick_ms: 0,
            test_input: false,
            test_pad: None,
            test_pad_read_ms: 0,
            test_diag_ms: 0,
            ticks: 0,

            move_order: None,
            idle_check_ms: 0,
            fire_ms: 0,
            melee_started_ms: 0,
            melee_until_ms: 0,
            melee_rearm: false,
            melee_direct: false,
            melee_check_ms: 0,
            melee_target: None,
            melee_logged: false,
            fire_orders: 0,
            p2_last_shot: 0,
            police: PoliceModels::default(),
            police_engage_ms: 0,
            rearm_ms: 0,
            reticle: Reticle::new(),
            gun_held: false,
            gun_state: "-",
            stick_idle_since_ms: 0,
            drive_ms: 0,
            drive_steer: 0.0,
            drive_going: false,
        }
    }

    /// Forgets what Player 2's ped was told to do (a new ped, or co-op starting or stopping).
    fn reset_drive(&mut self) {
        self.move_order = None;
        self.idle_check_ms = 0;
        self.melee_started_ms = 0;
        self.melee_until_ms = 0;
        self.melee_rearm = false;
        self.melee_direct = false;
        self.melee_target = None;
        self.stick_idle_since_ms = 0;
        self.drive_ms = 0;
        self.drive_going = false;
    }

    fn tether_distance(&self) -> f32 {
        TETHER_PRESETS_M[self.tether_idx.min(TETHER_PRESETS_M.len() - 1)]
    }

    fn load_settings(&mut self, g: &Game<'_>) {
        let store = g.store();
        if let Some(v) = store.get_i64("couch_coop.input_mode") {
            self.input_mode = P2InputMode::from_idx(v);
        }
        if let Some(v) = store.get_i64("couch_coop.camera_mode") {
            self.camera_mode = CameraMode::from_idx(v);
        }
        if let Some(v) = store.get_i64("couch_coop.health_mode") {
            self.health_mode = HealthMode::from_idx(v);
        }
        if let Some(v) = store.get_bool("couch_coop.friendly_fire") {
            self.friendly_fire = v;
        }
        if let Some(v) = store.get_bool("couch_coop.auto_board") {
            self.auto_board = v;
        }
        if let Some(v) = store.get_i64("couch_coop.tether_idx") {
            if v >= 0 && (v as usize) < TETHER_PRESETS_M.len() {
                self.tether_idx = v as usize;
            }
        }
        self.block_p2_from_p1 = resolve_block_p2_setting(
            self.toml_block_p2_from_p1.or_else(read_block_p2_toml),
            store.get_bool("couch_coop.block_p2_from_p1"),
        );
    }

    fn save_settings(&self, g: &Game<'_>) {
        let store = g.store();
        let _ = store.set("couch_coop.input_mode", self.input_mode.as_idx());
        let _ = store.set("couch_coop.block_p2_from_p1", self.block_p2_from_p1);
        let _ = store.set("couch_coop.camera_mode", self.camera_mode.as_idx());
        let _ = store.set("couch_coop.health_mode", self.health_mode.as_idx());
        let _ = store.set("couch_coop.friendly_fire", self.friendly_fire);
        let _ = store.set("couch_coop.auto_board", self.auto_board);
        let _ = store.set("couch_coop.tether_idx", self.tether_idx as i64);
        save_block_p2_toml(self.block_p2_from_p1);
    }

    fn p1_block_controller_count(&self) -> usize {
        if self.pads.last_controller_count > 0 {
            self.pads.last_controller_count
        } else {
            self.pads
                .p1_devices
                .as_ref()
                .map_or(self.pads.gi_devices.len(), |v| v.len())
        }
    }

    /// Computes what `SuppressTarget` applies during gameplay (`menu_open = false`), for live UI
    /// status display while the player is inspecting the menu.
    fn p1_block_preview_target(&self) -> SuppressTarget {
        let p2_src = effective_p2_source(self.input_mode, self.last_p2_source, self.pad_source, self.claimed);
        pads::resolve_suppress_target(
            self.block_p2_from_p1,
            self.active,
            false,
            self.input_mode == P2InputMode::Keyboard,
            p2_src,
            &self.pads.gi_devices,
            self.pads.p1_devices.as_deref(),
            self.p1_block_controller_count(),
        )
    }

    /// Live right-column status for the `Block P2 Pad from P1` menu row.
    fn p1_block_detail(&self) -> String {
        if !self.block_p2_from_p1 {
            return String::from("Off");
        }
        if self.input_mode == P2InputMode::Keyboard {
            return String::from("On (P2 is Keyboard)");
        }
        let p2_src = effective_p2_source(self.input_mode, self.last_p2_source, self.pad_source, self.claimed);
        if matches!(p2_src, Some(Source::GameUser(_))) {
            return String::from("On (already separate user)");
        }
        if !self.active {
            return match p2_src {
                Some(src) => format!("On (will block {})", src.label(self.pads.make_of(src))),
                None => String::from("On (waiting for pad)"),
            };
        }
        if self.p1_block_preview_target() != SuppressTarget::None {
            match p2_src {
                Some(src) => format!("On (blocking {})", src.label(self.pads.make_of(src))),
                None => String::from("On (blocking P2 pad)"),
            }
        } else {
            String::from("On (waiting for pad)")
        }
    }

    fn status_summary(&self) -> String {
        let pad_str = match (self.input_mode, self.last_p2_connected, self.last_p2_source) {
            (P2InputMode::Keyboard, _, _) => String::from("Keyboard IJKL"),
            (_, true, Some(src)) => src.label(self.pads.make_of(src)),
            (P2InputMode::Auto, false, _) if self.auto_ambiguous => String::from("P2: hold View/Share 1 s"),
            (_, false, _) => String::from("No P2 Pad"),
            _ => String::from("Ready"),
        };
        if !self.active {
            return format!("{pad_str} · Off");
        }
        let p2_str = if self.p2_handle.is_some() {
            format!("{} ({:.0}m)", self.p2_identity.name(), self.last_distance_m)
        } else {
            String::from("Spawning P2...")
        };
        let block_tag = if self.block_p2_from_p1
            && (self.last_p1_block_target != SuppressTarget::None
                || self.p1_block_preview_target() != SuppressTarget::None)
        {
            " · P1 blocked"
        } else {
            ""
        };
        format!("{pad_str} · {p2_str}{block_tag}")
    }
}

/// Refreshes connected controller sources (used on menu open and when cycling `P2 Input`,
/// even if the player was previously on `Keyboard (IJKL)`).
fn refresh_connected_sources(st: &mut State, now_ms: u64) {
    st.pads.scan();
    st.pad_scan_ms = now_ms;
    let (cands, _) = st.pads.candidates(now_ms);
    st.connected_sources = cands
        .iter()
        .filter(|c| c.connected)
        .map(|c| c.source)
        .collect();
}

/// Synchronizes the `Pad_Update` P1-suppression hook with the current co-op / menu / P2 pad state.
fn sync_p1_block(st: &mut State, menu_open: bool) {
    if st.block_p2_from_p1 && !pads::p1_block_hook_installed() {
        let _ = pads::install_p1_block_hook();
    }
    let p2_src = effective_p2_source(st.input_mode, st.last_p2_source, st.pad_source, st.claimed);
    let controllers = st.p1_block_controller_count();
    let target = pads::resolve_suppress_target(
        st.block_p2_from_p1,
        st.active,
        menu_open,
        st.input_mode == P2InputMode::Keyboard,
        p2_src,
        &st.pads.gi_devices,
        st.pads.p1_devices.as_deref(),
        controllers,
    );
    pads::set_p1_block_target(target);
    if target != st.last_p1_block_target {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        viper::log!("couch-coop: P1 pad block {:?} -> {:?}", st.last_p1_block_target, target);
        st.last_p1_block_target = target;
    }
}

/// The test hook's pad file next to the game (`mods\viper_couch_coop.p2pad`).
fn read_test_pad_file() -> Option<XInputGamepad> {
    let dir = sys::exe_dir();
    if dir.is_empty() {
        return None;
    }
    let path = sys::WidePath::join(&[&dir], "mods\\viper_couch_coop.p2pad");
    let bytes = sys::read_file(&path, 4096)?;
    Some(parse_test_pad(&String::from_utf8_lossy(&bytes)))
}

/// How often Auto looks over every source (reading empty XInput slots is slow), and how often new
/// GameInput devices are looked for.
const PAD_PICK_MS: u64 = 250;
const PAD_SCAN_MS: u64 = 1_000;

/// Polls Player 2's live input device according to `mode` (or the test pad, when the hook is on
/// and its file exists).
fn read_p2_controls(st: &mut State, now_ms: u64) -> P2Controls {
    if st.test_input {
        if now_ms.saturating_sub(st.test_pad_read_ms) >= TEST_PAD_READ_MS {
            st.test_pad_read_ms = now_ms;
            let pad = read_test_pad_file();
            if pad != st.test_pad {
                viper::log!("couch-coop: test pad {:?}", pad);
            }
            st.test_pad = pad;
        }
        if let Some(pad) = st.test_pad {
            return controls_from_pad(&pad, None);
        }
    }
    if st.input_mode == P2InputMode::Keyboard && win32::focused_window().is_none() {
        return P2Controls::default();
    }
    if st.input_mode != P2InputMode::Keyboard
        && (st.pad_scan_ms == 0 || now_ms.saturating_sub(st.pad_scan_ms) >= PAD_SCAN_MS)
    {
        st.pad_scan_ms = now_ms;
        st.pads.scan();
    }
    match st.input_mode {
        P2InputMode::Keyboard => {
            let kb = read_game_keyboard();
            controls_from_keyboard(&kb)
        }
        P2InputMode::Device(src) => match st.pads.read(src) {
            Some(pad) => controls_from_pad(&pad, Some(src)),
            None => P2Controls::default(),
        },
        P2InputMode::Auto => read_auto(st, now_ms),
    }
}

/// Auto: keeps reading Player 2's device and, a few times a second (or when it stops answering),
/// looks over every source again.
fn read_auto(st: &mut State, now_ms: u64) -> P2Controls {
    if let Some(src) = st.claimed.or(st.pad_source) {
        if now_ms.saturating_sub(st.pad_pick_ms) < PAD_PICK_MS {
            if let Some(pad) = st.pads.read(src) {
                st.pad_seen_ms = now_ms;
                return controls_from_pad(&pad, Some(src));
            }
        }
    }
    st.pad_pick_ms = now_ms;
    let (cands, controllers) = st.pads.candidates(now_ms);
    st.connected_sources = cands
        .iter()
        .filter(|c| c.connected)
        .map(|c| c.source)
        .collect();
    let lost = now_ms.saturating_sub(st.pad_seen_ms) >= PAD_LOST_GRACE_MS;
    if let Some(c) = st.claimed {
        if !cands.iter().any(|x| x.source == c && x.connected) && lost {
            viper::log!("couch-coop: claimed pad {c:?} gone");
            st.claimed = None;
        }
    }
    let pick = st.claimed.or_else(|| pick_auto(&cands, st.pad_source, lost, controllers));
    st.auto_ambiguous = pick.is_none() && controllers >= 2;
    if st.auto_ambiguous {
        // Every pad looks like Player 1's (a runtime that gives the game all pads as player 1):
        // Player 2 holds View / Share on their own pad for a second to take it.
        let mut held = None;
        for c in cands.iter().filter(|c| c.connected) {
            if st.pads.read(c.source).is_some_and(|p| p.buttons & BTN_BACK != 0) {
                held = Some(c.source);
                break;
            }
        }
        let claimed = match held {
            Some(src) => st.claim.update(src, true, now_ms),
            None => {
                st.claim = Claim::default();
                None
            }
        };
        if let Some(src) = claimed {
            viper::log!("couch-coop: Player 2 claimed {src:?}");
            st.claimed = Some(src);
            st.claim = Claim::default();
        }
    }
    let Some(src) = st.claimed.or(pick) else {
        return P2Controls::default();
    };
    match st.pads.read(src) {
        Some(pad) => {
            if st.pad_source != Some(src) {
                viper::log!("couch-coop: Player 2 pad: {}", src.label(st.pads.make_of(src)));
            }
            st.pad_source = Some(src);
            st.pad_seen_ms = now_ms;
            controls_from_pad(&pad, Some(src))
        }
        None => P2Controls::default(),
    }
}

/// Invokes GTA VI's verified `TASK_CROUCH` command (`0x6794_53DC_5EB4_A040`).
fn issue_crouch_task(ped: &Ped<'_>, duration_ms: i32) {
    if let Ok(h) = ped.handle() {
        let mut a = Args::new();
        a.handle(h).i32(duration_ms);
        // SAFETY: `(Handle ped, i32 ms)` matches verified `TASK_CROUCH` layout.
        unsafe { raw_cmd::call(&g_layout::TASK_CROUCH, &a, 0) };
    }
}

/// Finds an existing story partner protagonist (Lucia / Jason) near Player 1.
fn find_existing_partner<'g>(g: &'g Game<'g>) -> Option<(Ped<'g>, P2Identity)> {
    let me = g.player().ok()?;
    let my_addr = me.entity().address();
    let my_pos = me.position().ok()?;
    let my_model = me.model().ok();

    let identity_of = |ped: &Ped<'_>| -> P2Identity {
        match ped.model().ok() {
            Some(m) if m == LUCIA_MODEL => P2Identity::Lucia,
            Some(m) if m == JASON_MODEL => P2Identity::Jason,
            _ => P2Identity::Companion,
        }
    };

    // 1. Official secondary protagonist native.
    if let Some(res) =
        unsafe { g.call_by_hash(NATIVE_VI_GET_SECONDARY_PLAYER_PED, &Args::new(), 2) }
    {
        let h = res.handle();
        if let Ok(ent) = g.entity_from_handle(h) {
            if let Some(ped) = ent.as_ped() {
                if ped.entity().address() != my_addr && ped.is_alive() {
                    if let Ok(pos) = ped.position() {
                        if my_pos.distance(pos) <= 120.0 {
                            return Some((ped, identity_of(&ped)));
                        }
                    }
                }
            }
        }
    }

    // 2. Opposite protagonist model in the nearby ped pool.
    let preferred = match my_model {
        Some(m) if m == JASON_MODEL => Some(LUCIA_MODEL),
        Some(m) if m == LUCIA_MODEL => Some(JASON_MODEL),
        _ => None,
    };
    let nearby = g.nearby_peds(100.0).ok()?;
    for ped in nearby {
        if ped.entity().address() == my_addr || !ped.is_alive() {
            continue;
        }
        let m = ped.model().ok();
        let matched = match preferred {
            Some(pref) => m == Some(pref),
            None => m == Some(LUCIA_MODEL) || m == Some(JASON_MODEL),
        };
        if matched {
            return Some((ped, identity_of(&ped)));
        }
    }

    None
}

/// Ensures Player 2's ped exists (reusing story partner or spawning opposite protagonist),
/// applies relationship group / blip / initial loadout, and returns the live `Ped`.
fn ensure_p2_ped<'g>(g: &'g Game<'g>, st: &mut State, now_ms: u64) -> Option<Ped<'g>> {
    if let Some(h) = st.p2_handle {
        if let Some(p) = g.ped_from_handle(h) {
            if p.is_alive() {
                return Some(p);
            }
        }
        // Handle became invalid; clean up stale blip and re-acquire.
        if let Some(b) = st.p2_blip.take() {
            let _ = g.remove_blip(b);
        }
        st.p2_handle = None;
        st.p2_spawned_by_us = false;
    }

    if now_ms.saturating_sub(st.last_spawn_try_ms) < SPAWN_RETRY_MS {
        return None;
    }
    st.last_spawn_try_ms = now_ms;

    // 1. Try reusing the live story partner first.
    if let Some((partner, id)) = find_existing_partner(g) {
        if let Ok(h) = partner.handle() {
            setup_p2_ped(g, st, &partner, h, id, false);
            return Some(partner);
        }
    }

    // 2. Otherwise spawn the opposite protagonist (or safe fallback model) next to P1.
    let me = g.player().ok()?;
    let my_pos = me.position().ok()?;
    let my_heading = me.heading().unwrap_or(0.0);
    let my_model = me.model().ok();

    let (desired_model, desired_id) = match my_model {
        Some(m) if m == JASON_MODEL => (LUCIA_MODEL, P2Identity::Lucia),
        Some(m) if m == LUCIA_MODEL => (JASON_MODEL, P2Identity::Jason),
        Some(m) => (m, P2Identity::Companion),
        None => return None,
    };

    let spawn_pos = my_pos + math::forward(my_heading + core::f32::consts::FRAC_PI_2) * 2.0;
    match g.spawn_ped(desired_model, spawn_pos, my_heading) {
        Ok(ped) => {
            if let Ok(h) = ped.handle() {
                setup_p2_ped(g, st, &ped, h, desired_id, true);
                return Some(ped);
            }
            let _ = ped.entity().delete();
            None
        }
        Err(viper::Error::ModelStreaming) => {
            // Model is streaming asynchronously; we will retry on the next SPAWN_RETRY_MS tick.
            None
        }
        Err(_) => {
            // Fallback to P1's own already-loaded model if opposite protagonist isn't available.
            if let Some(fallback) = my_model.filter(|&m| m != desired_model) {
                if let Ok(ped) = g.spawn_ped(fallback, spawn_pos, my_heading) {
                    if let Ok(h) = ped.handle() {
                        setup_p2_ped(g, st, &ped, h, P2Identity::Companion, true);
                        return Some(ped);
                    }
                    let _ = ped.entity().delete();
                }
            }
            None
        }
    }
}

fn setup_p2_ped(
    g: &Game<'_>,
    st: &mut State,
    ped: &Ped<'_>,
    handle: ScriptHandle,
    identity: P2Identity,
    spawned_by_us: bool,
) {
    let _ = ped.set_relationship_group(RelationshipGroup::PLAYER);
    let _ = ped.clear_tasks();
    let _ = ped.set_accuracy(75);
    apply_p2_health_mode(ped, st.health_mode, st.friendly_fire);
    st.p2_applied_proofs = st.health_mode == HealthMode::Invincible;

    if let Some(old_blip) = st.p2_blip.take() {
        let _ = g.remove_blip(old_blip);
    }
    if let Ok(blip) = g.add_blip_on_ped(BlipType::FRIENDLY, ped) {
        let _ = g.set_blip_style(blip, BlipType::BLUE, true);
        let _ = g.set_blip_name(blip, "Player 2");
        st.p2_blip = Some(blip);
    }

    st.p2_handle = Some(handle);
    st.p2_identity = identity;
    st.p2_spawned_by_us = spawned_by_us;
    st.p2_aim_yaw = ped.heading().unwrap_or(0.0);
    st.p2_aim_pitch = 0.0;
    st.reset_drive();
    st.p2_last_health = ped.health().ok();

    equip_p2_weapon_slot(g, ped, st.weapon_slot, false);
    viper::log!(
        "couch-coop: P2 ready ({}, spawned={})",
        identity.name(),
        spawned_by_us
    );
}

fn apply_p2_health_mode(ped: &Ped<'_>, mode: HealthMode, friendly_fire: bool) {
    match mode {
        HealthMode::Invincible => {
            for dt in DamageType::all() {
                let _ = ped.set_proof(dt, true);
            }
        }
        HealthMode::AutoRevive | HealthMode::Normal => {
            for dt in DamageType::all() {
                let _ = ped.set_proof(dt, false);
            }
            // When Friendly Fire is Off, prevent accidental vehicle-ramming kills from P1.
            if !friendly_fire {
                let _ = ped.set_proof(DamageType::VEHICLE, true);
            }
        }
    }
}

/// Picks a verified weapon from the game's live weapon catalog for `slot`.
fn find_weapon_for_slot(g: &Game<'_>, slot: WeaponSlot) -> Option<Weapon> {
    let keywords = slot.group_keywords();
    if keywords.is_empty() {
        return None;
    }
    let list = g.weapons();
    for kw in keywords {
        if let Some(w) = list.iter().find(|m| {
            m.group.to_ascii_lowercase().contains(kw) || m.name.to_ascii_lowercase().contains(kw)
        }) {
            return Some(w.weapon);
        }
    }
    list.first().map(|m| m.weapon)
}

fn equip_p2_weapon_slot(g: &Game<'_>, ped: &Ped<'_>, slot: WeaponSlot, notify: bool) {
    match slot {
        WeaponSlot::Unarmed => {
            let _ = ped.holster_weapon();
            if notify {
                let _ = g.notify("P2 Weapon: Unarmed");
            }
        }
        _ => {
            if let Some(w) = find_weapon_for_slot(g, slot) {
                let _ = g.give_weapon(ped, w, P2_AMMO_GRANT);
                let _ = ped.select_weapon(w);
                if notify {
                    let _ = g.notify(&format!("P2 Weapon: {}", slot.label()));
                }
            } else if notify {
                let _ = g.notify("P2 Weapon: None available");
            }
        }
    }
}

/// Finds the first free seat in `veh` for Player 2 (preferring passenger seats when P1 is driving,
/// or driver seat if P1 is a passenger and the driver seat is free).
fn pick_seat_for_p2(veh: &Vehicle<'_>, prefer_passenger: bool) -> Option<Seat> {
    let max_pass = veh.passenger_seats().unwrap_or(0).min(15) as u8;
    if !prefer_passenger && veh.is_seat_free(Seat::Driver).unwrap_or(false) {
        return Some(Seat::Driver);
    }
    for i in 0..max_pass {
        let seat = Seat::Passenger(i);
        if veh.is_seat_free(seat).unwrap_or(false) {
            return Some(seat);
        }
    }
    if prefer_passenger && veh.is_seat_free(Seat::Driver).unwrap_or(false) {
        return Some(Seat::Driver);
    }
    None
}

/// Handles P2 pressing the Enter/Exit Vehicle button (`Y` / `Triangle` / `U`).
fn handle_p2_vehicle_toggle(g: &Game<'_>, p1: &Ped<'_>, p2: &Ped<'_>) {
    if let Ok(Some(cur_veh)) = p2.vehicle() {
        let _ = p2.leave_vehicle(&cur_veh);
        return;
    }

    // Prefer P1's vehicle if P1 is inside one.
    if let Ok(Some(p1_veh)) = p1.vehicle() {
        let p1_is_driver = p1_veh
            .driver()
            .ok()
            .flatten()
            .is_some_and(|d| d.entity().address() == p1.entity().address());
        if let Some(seat) = pick_seat_for_p2(&p1_veh, p1_is_driver) {
            let _ = p2.enter_vehicle(&p1_veh, seat, Gait::Sprint, Some(VEHICLE_BOARD_TIMEOUT_MS));
            return;
        }
    }

    // Otherwise try nearest vehicle within 8m of P2.
    if let Ok(p2_pos) = p2.position() {
        if let Ok(vehs) = g.entities_near(viper::EntityKind::Vehicle, p2_pos, 8.0) {
            for ent in vehs {
                if let Some(veh) = ent.as_vehicle() {
                    if let Some(seat) = pick_seat_for_p2(&veh, false) {
                        let _ = p2.enter_vehicle(
                            &veh,
                            seat,
                            Gait::Sprint,
                            Some(VEHICLE_BOARD_TIMEOUT_MS),
                        );
                        return;
                    }
                }
            }
        }
    }
}

/// Teleports / regroups Player 2 safely next to Player 1 (or into P1's vehicle if P1 is driving).
fn teleport_p2_to_p1(g: &Game<'_>, p1: &Ped<'_>, p2: &Ped<'_>, notify: bool) {
    let _ = p2.clear_tasks();
    if let Ok(Some(p1_veh)) = p1.vehicle() {
        let p1_is_driver = p1_veh
            .driver()
            .ok()
            .flatten()
            .is_some_and(|d| d.entity().address() == p1.entity().address());
        if let Some(seat) = pick_seat_for_p2(&p1_veh, p1_is_driver) {
            if p2.put_in_vehicle(&p1_veh, seat).is_ok() {
                if notify {
                    let _ = g.notify("P2 boarded your vehicle.");
                }
                return;
            }
        }
    }

    if let (Ok(p1_pos), Ok(p1_heading)) = (p1.position(), p1.heading()) {
        let dest = p1_pos - math::forward(p1_heading) * 2.2;
        let _ = p2.leave_any_vehicle(0, true);
        let _ = p2.teleport(dest);
        let _ = p2.set_heading(p1_heading);
        if notify {
            let _ = g.notify("P2 regrouped to Player 1.");
        }
    }
}

/// Finds the best hostile/targetable ped in front of P2 within `AIM_ASSIST_RADIUS_M`.
fn find_aim_assist_target<'g>(
    g: &'g Game<'g>,
    p1_addr: usize,
    p2: &Ped<'g>,
    aim_yaw: f32,
) -> Option<(Ped<'g>, Vec3)> {
    let p2_pos = p2.position().ok()?;
    let p2_addr = p2.entity().address();
    let aim_fwd = math::forward(aim_yaw);

    let mut best: Option<(f32, Ped<'g>, Vec3)> = None;
    for ped in g.peds_near(p2_pos, AIM_ASSIST_RADIUS_M) {
        let addr = ped.entity().address();
        if addr == p1_addr || addr == p2_addr || !ped.is_alive() {
            continue;
        }
        if ped.death_state().map(|d| d.is_dead()).unwrap_or(true) {
            continue;
        }
        let Ok(pos) = ped.position() else { continue };
        let to = pos - p2_pos;
        let dist = to.length();
        if dist < 0.8 {
            continue;
        }
        let dir = Vec3::new(to.x, to.y, 0.0);
        let flat_len = dir.length();
        if flat_len < 1e-4 {
            continue;
        }
        let dot = (dir * (1.0 / flat_len)).dot(aim_fwd);
        if dot < AIM_ASSIST_MIN_DOT {
            continue;
        }
        // Score favors closer targets more aligned with P2's aim direction.
        let score = dist - dot * 12.0;
        if best.as_ref().is_none_or(|(b_score, _, _)| score < *b_score) {
            best = Some((score, ped, pos + Vec3::new(0.0, 0.0, 0.9)));
        }
    }
    best.map(|(_, ped, aim_pos)| (ped, aim_pos))
}

/// Releases the dynamic shared camera back to GTA VI's native gameplay camera.
fn release_shared_camera(g: &Game<'_>, st: &mut State, blend_ms: u32) {
    if st.shared_cam_active {
        let _ = g.stop_rendering_cameras(blend_ms);
        st.shared_cam_active = false;
    }
    if let Some(cam) = st.shared_cam.take() {
        cam.destroy();
    }
    st.shared_cam_pos = None;
    st.shared_cam_target = None;
}

/// Updates the San Andreas-style shared-screen dynamic camera.
fn update_shared_camera(
    g: &Game<'_>,
    st: &mut State,
    p1_pos: Vec3,
    p2_pos: Vec3,
    same_vehicle: bool,
    menu_open: bool,
    dt_s: f32,
) {
    let sep = p1_pos.distance(p2_pos);
    let p1_aiming = g.is_aiming();
    let want_active = should_shared_cam_be_active(
        st.camera_mode,
        st.shared_cam_active,
        sep,
        same_vehicle,
        p1_aiming,
        menu_open,
    );

    if !want_active {
        if st.shared_cam_active || st.shared_cam.is_some() {
            release_shared_camera(g, st, CAM_BLEND_OUT_MS);
        }
        return;
    }

    if !st.shared_cam_active {
        let gp = g.gameplay_camera();
        st.shared_cam_yaw = gp.rotation.yaw;
        st.shared_cam_pos = Some(gp.position);
        st.shared_cam_target = Some((p1_pos + p2_pos) * 0.5 + Vec3::new(0.0, 0.0, 1.15));
    }

    let frame = compute_shared_camera(
        p1_pos,
        p2_pos,
        st.shared_cam_yaw,
        st.shared_cam_pos,
        st.shared_cam_target,
        dt_s,
    );
    st.shared_cam_pos = Some(frame.position);
    st.shared_cam_target = Some(frame.target);

    let view = CameraView {
        position: frame.position,
        rotation: frame.rotation,
        fov: frame.fov,
    };

    if let Some(cam) = st.shared_cam {
        if cam.exists() {
            let _ = cam.set_view(view);
            if !st.shared_cam_active {
                if g.render_cameras(&cam, CAM_BLEND_IN_MS).is_ok() {
                    st.shared_cam_active = true;
                }
            }
            return;
        }
        st.shared_cam = None;
    }

    if let Ok(cam) = g.create_camera(view.position, view.rotation, view.fov) {
        if g.render_cameras(&cam, CAM_BLEND_IN_MS).is_ok() {
            st.shared_cam = Some(cam);
            st.shared_cam_active = true;
        } else {
            cam.destroy();
        }
    }
}

/// Starts Couch Co-op mode.
fn start_coop(g: &Game<'_>, st: &mut State) -> Result<()> {
    if st.active {
        return Ok(());
    }
    st.active = true;
    st.last_spawn_try_ms = 0;
    st.reset_drive();
    let now = g.now_ms();
    sync_p1_block(st, bus::any_menu_blocking(now));
    let _ = ensure_p2_ped(g, st, now);
    let _ = g.notify("Couch Co-op active! Player 2 joined.");
    viper::log!(
        "couch-coop: started (input={:?}, cam={:?}, block_p2_from_p1={})",
        st.input_mode,
        st.camera_mode,
        st.block_p2_from_p1
    );
    Ok(())
}

/// Stops Couch Co-op mode and cleans up scripted cam, blips, and spawned P2 ped.
fn stop_coop(g: &Game<'_>, st: &mut State, silent: bool, instant_cam: bool) {
    st.active = false;
    sync_p1_block(st, false);
    release_shared_camera(g, st, if instant_cam { 0 } else { CAM_BLEND_OUT_MS });

    if let Some(b) = st.p2_blip.take() {
        let _ = g.remove_blip(b);
    }

    if let Some(h) = st.p2_handle.take() {
        if let Some(p2) = g.ped_from_handle(h) {
            if st.p2_spawned_by_us {
                let _ = p2.entity().delete();
            } else {
                // Story partner: restore normal proofs and hand back to default AI cleanly.
                for dt in DamageType::all() {
                    let _ = p2.set_proof(dt, false);
                }
                // `clear_tasks` leaves a directly given gun task.
                let _ = p2.stop_aiming();
                let _ = p2.clear_tasks();
            }
        }
    }
    st.reticle.release(g);
    st.p2_spawned_by_us = false;
    st.gun_held = false;
    st.gun_state = "-";
    st.reset_drive();
    st.p2_last_health = None;
    st.last_distance_m = 0.0;

    if !silent {
        let _ = g.notify("Couch Co-op stopped.");
    }
    viper::log!("couch-coop: stopped");
}

/// Main co-op tick (every hook call): polls P2 input, handles drop-in/drop-out, drives P2 movement/combat/
/// vehicles/health/tether, and updates the San Andreas shared camera.
fn coop_tick(g: &Game<'_>, st: &mut State) -> Result<()> {
    let now_ms = g.now_ms();
    let dt_s = if st.last_tick_ms == 0 {
        TICK_MS as f32 / 1000.0
    } else {
        (now_ms.saturating_sub(st.last_tick_ms) as f32 / 1000.0).clamp(0.001, 0.25)
    };
    st.last_tick_ms = now_ms;
    st.ticks = st.ticks.wrapping_add(1);

    let menu_open = bus::any_menu_blocking(now_ms);
    let controls = read_p2_controls(st, now_ms);
    let stick_moving = controls.move_x.abs() > 0.05 || controls.move_y.abs() > 0.05;
    if stick_moving {
        st.stick_idle_since_ms = 0;
    } else if st.stick_idle_since_ms == 0 {
        st.stick_idle_since_ms = now_ms;
    }
    let stick_idle_ms = if st.stick_idle_since_ms == 0 { 0 } else { now_ms - st.stick_idle_since_ms };
    st.last_p2_connected = controls.connected;
    st.last_p2_source = controls.source;
    sync_p1_block(st, menu_open);

    // Update rising edges (only when no mod menu is open so Start/buttons don't clash).
    let rising = if menu_open {
        st.edges.update(controls.edge_bits);
        0
    } else {
        st.edges.update(controls.edge_bits)
    };

    // Controller #2 `Start` button toggles co-op drop-in / drop-out on the fly!
    if (rising & EDGE_START) != 0 {
        if st.active {
            stop_coop(g, st, false, false);
        } else {
            let _ = start_coop(g, st);
        }
        return Ok(());
    }

    if !st.active {
        return Ok(());
    }

    let Ok(p1) = g.player() else {
        return Ok(());
    };
    let Ok(p1_pos) = p1.position() else {
        return Ok(());
    };
    let p1_addr = p1.entity().address();
    let p1_heading = p1.heading().unwrap_or(0.0);

    let Some(p2) = ensure_p2_ped(g, st, now_ms) else {
        return Ok(());
    };
    let Ok(p2_pos) = p2.position() else {
        return Ok(());
    };

    let dist = p1_pos.distance(p2_pos);
    st.last_distance_m = dist;

    // 1. P2 Health Mode & Friendly Fire protection.
    match st.health_mode {
        HealthMode::Invincible => {
            if !st.p2_applied_proofs {
                apply_p2_health_mode(&p2, st.health_mode, st.friendly_fire);
                st.p2_applied_proofs = true;
            }
            if let (Ok(hp), Ok(max_hp)) = (p2.health(), p2.max_health()) {
                if hp < max_hp {
                    let _ = p2.set_health(max_hp);
                }
            }
        }
        HealthMode::AutoRevive => {
            if let Ok(ds) = p2.death_state() {
                if ds.is_dead() {
                    if p2.resurrect().is_ok() {
                        if let Ok(max_hp) = p2.max_health() {
                            let _ = p2.set_health(max_hp);
                        }
                        let _ = g.notify("Player 2 revived!");
                    }
                } else if ds == DeathState::Downed {
                    if let Ok(max_hp) = p2.max_health() {
                        let _ = p2.set_health(max_hp);
                    }
                }
            }
        }
        HealthMode::Normal => {}
    }

    // Friendly Fire = Off: restore P2 health if P1 just fired and P2 immediately lost health.
    if !st.friendly_fire && st.health_mode != HealthMode::Invincible {
        let p1_fired = p1.last_fired_ms().unwrap_or(0);
        let cur_hp = p2.health().ok();
        if let (Some(prev), Some(cur)) = (st.p2_last_health, cur_hp) {
            if cur < prev && p1_fired != 0 && p1_fired != st.p2_last_p1_fired_ms {
                let _ = p2.set_health(prev);
            } else if cur < prev
                && p1_fired != 0
                && p1_fired.saturating_sub(st.p2_last_p1_fired_ms) <= FRIENDLY_FIRE_WINDOW_MS
            {
                let _ = p2.set_health(prev);
            }
        }
        st.p2_last_health = p2.health().ok();
        st.p2_last_p1_fired_ms = p1_fired;
    }

    // 2. Vehicle sharing & Auto-Board.
    let p1_veh = p1.vehicle().ok().flatten();
    let p2_veh = p2.vehicle().ok().flatten();
    let same_vehicle = match (&p1_veh, &p2_veh) {
        (Some(a), Some(b)) => a.entity().address() == b.entity().address(),
        _ => false,
    };

    // Auto-board waits until Player 2 has let go of the stick for a moment, so walking away from
    // the car isn't turned back into an enter order on every frame.
    if st.auto_board && stick_idle_ms >= 1_500 {
        match (&p1_veh, &p2_veh) {
            (Some(v1), None) => {
                if dist > 16.0 {
                    // P1 drove ahead: warp P2 into passenger seat so P2 isn't stranded.
                    if let Some(seat) = pick_seat_for_p2(v1, true) {
                        let _ = p2.put_in_vehicle(v1, seat);
                    }
                } else {
                    let entering = p2
                        .task_of(TaskKind::ENTER_VEHICLE)
                        .map(|t| t.status(g).is_active())
                        .unwrap_or(false);
                    if !entering {
                        if let Some(seat) = pick_seat_for_p2(v1, true) {
                            let _ = p2.enter_vehicle(
                                v1,
                                seat,
                                Gait::Sprint,
                                Some(VEHICLE_BOARD_TIMEOUT_MS),
                            );
                        }
                    }
                }
            }
            (None, Some(v2)) => {
                // If P1 exited and P2 is a passenger (not driving), exit with P1.
                let p2_is_driver = v2
                    .driver()
                    .ok()
                    .flatten()
                    .is_some_and(|d| d.entity().address() == p2.entity().address());
                if !p2_is_driver {
                    let leaving = p2
                        .task_of(TaskKind::LEAVE_VEHICLE)
                        .map(|t| t.status(g).is_active())
                        .unwrap_or(false);
                    if !leaving {
                        let _ = p2.leave_vehicle(v2);
                    }
                }
            }
            _ => {}
        }
    }

    // 3. Tether leash check (keeps P2 within configured radius).
    if evaluate_tether_regroup(p1_pos, p1_heading, p2_pos, st.tether_distance()).is_some() {
        teleport_p2_to_p1(g, &p1, &p2, false);
    }

    // 4. Shared-screen camera update.
    update_shared_camera(g, st, p1_pos, p2_pos, same_vehicle, menu_open, dt_s);

    if st.test_input && now_ms.saturating_sub(st.test_diag_ms) >= TEST_DIAG_MS {
        st.test_diag_ms = now_ms;
        log_p2_diag(g, st, &p2, p2_pos, &controls);
    }

    // Pause P2 gameplay actions while any VIper mod menu is open. A pad that is gone stops P2
    // where it is (before, its last walk order kept running).
    if menu_open || !controls.connected {
        st.reticle.hide(g);
        if st.move_order.take().is_some() {
            let _ = p2.stand_still(None);
        }
        return Ok(());
    }

    // 5. Discrete P2 button actions.
    if (rising & EDGE_REGROUP) != 0 {
        teleport_p2_to_p1(g, &p1, &p2, true);
        st.reset_drive();
        return Ok(());
    }
    if (rising & EDGE_VEHICLE) != 0 {
        st.move_order = None;
        st.idle_check_ms = now_ms;
        handle_p2_vehicle_toggle(g, &p1, &p2);
        return Ok(());
    }
    if (rising & EDGE_CYCLE_WEAPON) != 0 {
        st.weapon_slot = st.weapon_slot.next();
        equip_p2_weapon_slot(g, &p2, st.weapon_slot, true);
    }

    let on_foot = p2_veh.is_none();
    let armed = st.weapon_slot != WeaponSlot::Unarmed;
    let p2_addr = p2.entity().address();

    // 6. Melee in progress: let the strike play, then hand the ped back to the stick.
    if st.melee_until_ms != 0 {
        let elapsed = now_ms.saturating_sub(st.melee_started_ms);
        if st.melee_direct && st.melee_check_ms != 0 && now_ms >= st.melee_check_ms {
            // The game's melee task should be running by now; if it isn't, fight instead.
            st.melee_check_ms = 0;
            let started = melee::in_melee(g, &p2);
            if !st.melee_logged || st.test_input {
                st.melee_logged = true;
                viper::log!("couch-coop: direct melee {}", if started { "started" } else { "didn't start: fight order instead" });
            }
            if !started {
                st.melee_direct = false;
                if let Some(t) = st.melee_target.and_then(|h| g.ped_from_handle(h)) {
                    let _ = p2.fight(&t);
                }
            }
        }
        // B again during a melee: another strike, and more time.
        if (rising & EDGE_CROUCH_MELEE) != 0 && on_foot {
            if let Some(t) = st.melee_target.and_then(|h| g.ped_from_handle(h)) {
                if st.melee_direct {
                    let _ = melee::put_into_melee(g, &p2, &t);
                }
                st.melee_until_ms = now_ms + MELEE_WINDOW_MS;
            }
        }
        if now_ms >= st.melee_until_ms || (stick_moving && elapsed >= MELEE_STICK_CANCEL_MS) || !on_foot {
            end_melee(g, st, &p2);
        } else {
            return Ok(());
        }
    }

    // 7. Melee (`B`, or `RT` with no gun): a short fight order against the ped in front of P2.
    // Before, `B` gave the game's full combat task against whichever ped was nearest (behind P2,
    // a passer-by) and never ended it, so P2's combat AI kept the ped: it chased, took cover and
    // fired on its own, and the stick only won now and then.
    let melee_pressed = (rising & EDGE_CROUCH_MELEE) != 0 || (!armed && controls.rt > 0.25);
    if on_foot && melee_pressed {
        let facing = p2.heading().unwrap_or(st.p2_aim_yaw);
        if let Some(target) = find_melee_target(g, p1_addr, p2_addr, p2_pos, facing) {
            if armed {
                let _ = p2.holster_weapon();
                st.melee_rearm = true;
            }
            // The game's own melee task first (a real strike at the target); a short fight order
            // when the game has no such command.
            let direct = melee::put_into_melee(g, &p2, &target).unwrap_or(false);
            if direct || p2.fight(&target).is_ok() {
                st.melee_direct = direct;
                st.melee_check_ms = if direct { now_ms + MELEE_CHECK_MS } else { 0 };
                st.melee_target = target.handle().ok();
                st.melee_started_ms = now_ms;
                st.melee_until_ms = now_ms + MELEE_WINDOW_MS;
                st.move_order = None;
                if is_cop(g, st, &target) {
                    report_crime(g, &p1, Crime::AttackedCop);
                    let _ = target.fight(&p2);
                }
                if st.test_input {
                    viper::log!("couch-coop: P2 melee on ped {:#x} (direct={direct})", target.entity().address());
                }
                return Ok(());
            }
        } else if (rising & EDGE_CROUCH_MELEE) != 0 {
            issue_crouch_task(&p2, CROUCH_DURATION_MS);
            st.move_order = None;
            st.idle_check_ms = now_ms + CROUCH_DURATION_MS as u64;
        }
    }

    // 8. P2 Aiming (Right Stick + LT/RT aim-assist).
    let cam_yaw = if st.shared_cam_active {
        st.shared_cam_yaw
    } else {
        g.rendered_camera().rotation.yaw
    };

    if controls.aim_x.abs() > 0.01 || controls.aim_y.abs() > 0.01 {
        st.p2_aim_yaw = math::wrap_angle(st.p2_aim_yaw - controls.aim_x * AIM_YAW_RATE_RAD_S * dt_s);
        st.p2_aim_pitch = (st.p2_aim_pitch + controls.aim_y * AIM_PITCH_RATE_RAD_S * dt_s)
            .clamp(-AIM_PITCH_LIMIT_RAD, AIM_PITCH_LIMIT_RAD);
    }

    let wants_aim = armed && (controls.lt > 0.25 || controls.rt > 0.25);
    let aim_assist = if wants_aim {
        find_aim_assist_target(g, p1_addr, &p2, st.p2_aim_yaw)
    } else {
        None
    };
    if let Some((_, lock_pos)) = &aim_assist {
        let rot = look_at(p2_pos + Vec3::new(0.0, 0.0, 1.2), *lock_pos);
        st.p2_aim_yaw = rot.yaw;
        st.p2_aim_pitch = rot.pitch.clamp(-AIM_PITCH_LIMIT_RAD, AIM_PITCH_LIMIT_RAD);
    }
    let aim_point = match aim_assist {
        Some((_, pos)) => pos,
        None => {
            let dir = math::look_direction(Rotation {
                pitch: st.p2_aim_pitch,
                roll: 0.0,
                yaw: st.p2_aim_yaw,
            });
            p2_pos + Vec3::new(0.0, 0.0, 1.25) + dir * AIM_DISTANCE_M
        }
    };

    // 9. Aim and fire (on foot or as a drive-by): while RT is held, fire orders at the aim point.
    let aiming = on_foot && wants_aim;
    let firing = armed && controls.rt > 0.25;
    if aiming {
        if !st.gun_held {
            st.gun_held = true;
            // The gun task takes the script task slot: no walk orders while aiming.
            st.move_order = None;
            st.fire_ms = 0;
        }
        // The gun task holds the aim pose; rounds go straight through the weapon (the game's AI
        // gun task aims for a scripted ped but doesn't pull the trigger).
        let r = p2.aim_at(aim_point);
        if r.is_err() && now_ms.saturating_sub(st.rearm_ms) >= REARM_MS {
            // Empty hands (the weapon wasn't drawn, or the game put it away): draw it again.
            st.rearm_ms = now_ms;
            equip_p2_weapon_slot(g, &p2, st.weapon_slot, false);
        }
        if r != Ok(GunTask::Ready) {
            // Until the gun task runs, at least face where P2 aims.
            let _ = p2.set_heading(st.p2_aim_yaw);
        }
        // Rounds don't need the gun task (they go through the weapon), only a gun in hand.
        if firing && r.is_ok() && now_ms.saturating_sub(st.fire_ms) >= FIRE_REISSUE_MS {
            match p2.fire_round_at(aim_point) {
                Ok(true) => {
                    st.fire_ms = now_ms;
                    st.fire_orders = st.fire_orders.wrapping_add(1);
                }
                Ok(false) => {}
                Err(e) => {
                    st.fire_ms = now_ms;
                    if st.test_input {
                        viper::log!("couch-coop: P2 round not fired: {e}");
                    }
                }
            }
        }
        let r = Some(r);
        if let Some(r) = r {
            let state = match r {
                Ok(GunTask::Ready) => "ready",
                Ok(GunTask::Starting) => "starting",
                Ok(GunTask::Waiting) => "waiting",
                Err(_) => "refused",
            };
            if st.test_input && state != st.gun_state {
                viper::log!("couch-coop: P2 gun task {} -> {state} ({r:?})", st.gun_state);
            }
            st.gun_state = state;
        }
    } else {
        if st.gun_held {
            st.gun_held = false;
            st.gun_state = "-";
            let _ = p2.stop_aiming();
        }
        if firing && now_ms.saturating_sub(st.fire_ms) >= FIRE_REISSUE_MS {
            st.fire_ms = now_ms;
            let _ = p2.shoot_at_coord(aim_point, Some(FIRE_ORDER_MS), FIRING_PATTERN_FULL_AUTO, true);
            st.fire_orders = st.fire_orders.wrapping_add(1);
        }
    }

    // Reticle: where P2 aims, and the locked target.
    let mut marks: Vec<(Mark, Vec3)> = Vec::new();
    if wants_aim || firing {
        marks.push((Mark::Reticle, aim_point));
        if let Some((t, _)) = &aim_assist {
            if let Ok(tp) = t.position() {
                marks.push((Mark::Locked, tp + Vec3::new(0.0, 0.0, 0.35)));
            }
        }
    } else if on_foot && !armed {
        let facing = p2.heading().unwrap_or(st.p2_aim_yaw);
        if let Some(t) = find_melee_target(g, p1_addr, p2_addr, p2_pos, facing) {
            if let Ok(tp) = t.position() {
                marks.push((Mark::InReach, tp + Vec3::new(0.0, 0.0, 0.35)));
            }
        }
    }
    st.reticle.draw(g, &marks);

    // Police: P2's shots are the team's crimes; cops near P2 fight her while the team is wanted.
    police_tick(g, st, &p1, &p2, p2_pos, aim_assist.as_ref().map(|(t, _)| t), now_ms);

    // 10. P2 On-Foot Locomotion (Left Stick / IJKL relative to shared/rendered camera).
    if !on_foot {
        st.move_order = None;
        if let Some(v) = &p2_veh {
            let p2_drives = v
                .driver()
                .ok()
                .flatten()
                .is_some_and(|d| d.entity().address() == p2_addr);
            // In Player 1's car P1 drives; in their own car Player 2 does.
            if p2_drives && !same_vehicle {
                drive_p2_vehicle(st, &p2, v, &controls, now_ms);
            }
        }
        return Ok(());
    }
    if aiming {
        // Standing while the gun task aims (it turns the ped to the target itself).
        return Ok(());
    }
    if let Some((_, move_heading, gait)) =
        stick_to_world_move(controls.move_x, controls.move_y, cam_yaw, controls.sprint_held)
    {
        if !aiming && controls.aim_x.abs() <= 0.05 {
            st.p2_aim_yaw = move_heading;
        }
        let gait = if aiming { Gait::Walk } else { gait };
        let status = if st.move_order.is_some() {
            p2.task_of(TaskKind::GO_TO).map(|t| t.status(g)).ok()
        } else {
            None
        };
        // Paused: the game's own AI is reacting (flee, cover, a fight) on top of the order.
        // Take the ped back at once instead of waiting for the reaction to end.
        if status == Some(viper::TaskStatus::Paused) {
            let _ = p2.clear_tasks();
        }
        let running = matches!(status, Some(viper::TaskStatus::Running | viper::TaskStatus::Waiting));
        if move_order_stale(st.move_order.as_ref(), move_heading, gait, p2_pos, running, now_ms) {
            let target = p2_pos + math::forward(move_heading) * MOVE_LOOKAHEAD_M;
            if p2.go_to(target, gait).is_ok() {
                st.move_order = Some(MoveOrder {
                    heading: move_heading,
                    gait,
                    target,
                    at_ms: now_ms,
                });
            }
        }
    } else {
        if st.move_order.take().is_some() {
            let _ = p2.stand_still(None);
            st.idle_check_ms = now_ms;
        } else if !aiming && now_ms >= st.idle_check_ms + IDLE_REASSERT_MS {
            st.idle_check_ms = now_ms;
            // Keep the idle ped for the pad: when the game's AI took it over (a flee or a fight
            // after gunfire, the story partner's follow), stand it still again. Getting in or out
            // of a vehicle is left alone.
            let active = |k: TaskKind| p2.task_of(k).map(|t| t.status(g)).ok();
            let still = active(TaskKind::STAND_STILL);
            let boarding = [TaskKind::ENTER_VEHICLE, TaskKind::LEAVE_VEHICLE]
                .iter()
                .any(|&k| active(k).is_some_and(|s| s.is_active()));
            if !boarding && still != Some(viper::TaskStatus::Running) {
                if still == Some(viper::TaskStatus::Paused) {
                    let _ = p2.clear_tasks();
                }
                let _ = p2.stand_still(None);
            }
        }
        if aiming {
            let _ = p2.set_heading(st.p2_aim_yaw);
        }
    }

    Ok(())
}

/// How often empty hands are given P2's weapon again while P2 aims.
const REARM_MS: u64 = 1_500;

/// Whether `ped` is law enforcement: a police model, or in a police vehicle.
fn is_cop(g: &Game<'_>, st: &mut State, ped: &Ped<'_>) -> bool {
    if ped.model().is_ok_and(|m| police::LAW_MODELS.contains(&m.hash())) {
        return true;
    }
    if !st.police.filled {
        st.police.filled = true;
        for vm in g.vehicle_models() {
            if police::is_police_vehicle_name(&vm.label()) {
                st.police.vehicles.insert(vm.model.hash());
            }
        }
    }
    ped.vehicle()
        .ok()
        .flatten()
        .and_then(|v| v.model().ok())
        .is_some_and(|m| st.police.vehicles.contains(&m.hash()))
}

/// Raises the team's (Player 1's) wanted level for a crime of Player 2's, as far as the game allows
/// (never above its current maximum, so "never wanted" and wanted-level cheats are kept).
fn report_crime(g: &Game<'_>, p1: &viper::Player<'_>, crime: Crime) {
    let current = p1.wanted_level().unwrap_or(0);
    let ignored = p1.ignored_by_police().unwrap_or(false);
    if let Some(level) = police::raised_level(current, g.max_wanted_level(), ignored, crime) {
        if p1.set_wanted_level(level).is_ok() {
            viper::log!("couch-coop: Player 2 {crime:?}: wanted level {current} -> {level}");
        }
    }
}

fn police_tick(
    g: &Game<'_>,
    st: &mut State,
    p1: &viper::Player<'_>,
    p2: &Ped<'_>,
    p2_pos: Vec3,
    aim_target: Option<&Ped<'_>>,
    now_ms: u64,
) {
    let shot = p2.last_fired_ms().unwrap_or(0);
    if shot != 0 && shot != st.p2_last_shot {
        st.p2_last_shot = shot;
        if let Some(t) = aim_target.filter(|t| is_cop(g, st, t)) {
            report_crime(g, p1, Crime::AttackedCop);
            let _ = t.fight(p2);
        } else {
            let p2_addr = p2.entity().address();
            let witness = g
                .peds_near(p2_pos, police::WITNESS_RADIUS_M)
                .into_iter()
                .filter(|c| c.entity().address() != p2_addr && c.is_alive())
                .any(|c| is_cop(g, st, &c));
            if witness {
                report_crime(g, p1, Crime::ShotsNearCops);
            }
        }
    }
    if now_ms.saturating_sub(st.police_engage_ms) < police::ENGAGE_EVERY_MS {
        return;
    }
    st.police_engage_ms = now_ms;
    if p1.wanted_level().unwrap_or(0) == 0 {
        return;
    }
    let Ok(p1_pos) = p1.position() else { return };
    let p2_addr = p2.entity().address();
    let mut sent = 0;
    for c in g.peds_near(p2_pos, police::ENGAGE_RADIUS_M) {
        if sent >= police::ENGAGE_MAX {
            break;
        }
        if c.entity().address() == p2_addr || !c.is_alive() || !is_cop(g, st, &c) {
            continue;
        }
        let Ok(cp) = c.position() else { continue };
        if cp.distance(p2_pos) > cp.distance(p1_pos) {
            continue;
        }
        let fighting = c.task_of(TaskKind::FIGHT).map(|t| t.status(g).is_active()).unwrap_or(false);
        if !fighting && c.fight(p2).is_ok() {
            sent += 1;
        }
    }
    if sent > 0 && st.test_input {
        viper::log!("couch-coop: {sent} cop(s) sent after Player 2");
    }
}

/// Player 2 at the wheel: RT is the throttle (how fast), the left stick steers (the point ahead
/// turns with it). Without RT the car is brought to a stop once.
fn drive_p2_vehicle(st: &mut State, p2: &Ped<'_>, v: &Vehicle<'_>, c: &P2Controls, now_ms: u64) {
    let (Ok(pos), Ok(heading)) = (v.entity().position(), v.entity().heading()) else { return };
    if c.rt <= 0.25 {
        if st.drive_going {
            st.drive_going = false;
            // Arrived at once: the drive task brakes and holds the car.
            let _ = p2.drive_to(v, pos, 1.0, DrivingStyle::NORMAL, 50.0);
        }
        return;
    }
    let steer = drive_steer_bucket(c.move_x);
    if st.drive_going && steer == st.drive_steer && now_ms.saturating_sub(st.drive_ms) < DRIVE_REISSUE_MS {
        return;
    }
    let (target, speed) = drive_order(pos, heading, steer, c.rt);
    if p2.drive_to(v, target, speed, DrivingStyle::NORMAL, 2.0).is_ok() {
        st.drive_going = true;
        st.drive_steer = steer;
        st.drive_ms = now_ms;
    }
}

/// The stick's steering, in steps (so small wobbles don't re-give the order every frame).
fn drive_steer_bucket(stick_x: f32) -> f32 {
    let q = stick_x.clamp(-1.0, 1.0) / DRIVE_STEER_STEP;
    let n = if q >= 0.0 { (q + 0.5) as i32 } else { (q - 0.5) as i32 };
    n as f32 * DRIVE_STEER_STEP
}

/// The point a P2 driver heads for and how fast: `DRIVE_AHEAD_M` ahead of the car, turned by the
/// steering (right stick = right turn), at a speed from the trigger.
fn drive_order(pos: Vec3, heading: f32, steer: f32, rt: f32) -> (Vec3, f32) {
    let dir = math::forward(heading - steer * DRIVE_MAX_STEER_RAD);
    let speed = DRIVE_MIN_SPEED + (DRIVE_MAX_SPEED - DRIVE_MIN_SPEED) * rt.clamp(0.0, 1.0);
    (pos + dir * DRIVE_AHEAD_M, speed)
}

/// Ends a melee order: the fight task goes, the gun comes back if it was put away for the strike.
fn end_melee(g: &Game<'_>, st: &mut State, p2: &Ped<'_>) {
    if st.melee_direct {
        // The game's melee task is a scripted task of its own kind: clear it.
        let _ = p2.clear_tasks();
    } else if let Ok(h) = p2.handle() {
        Task::new(h, TaskKind::FIGHT).cancel(g);
    }
    st.melee_direct = false;
    st.melee_target = None;
    let _ = p2.stand_still(None);
    if st.melee_rearm {
        if let Some(w) = find_weapon_for_slot(g, st.weapon_slot) {
            let _ = p2.select_weapon(w);
        }
    }
    st.melee_rearm = false;
    st.melee_started_ms = 0;
    st.melee_until_ms = 0;
    st.move_order = None;
    st.idle_check_ms = g.now_ms();
}

/// The live ped P2 can hit: within reach and in front of `facing` (or right next to P2), never
/// Player 1. The closest wins.
fn find_melee_target<'g>(
    g: &'g Game<'g>,
    p1_addr: usize,
    p2_addr: usize,
    p2_pos: Vec3,
    facing: f32,
) -> Option<Ped<'g>> {
    let fwd = math::forward(facing);
    let mut best: Option<(f32, Ped<'g>)> = None;
    for cand in g.peds_near(p2_pos, MELEE_STRIKE_RADIUS_M) {
        let a = cand.entity().address();
        if a == p1_addr || a == p2_addr || !cand.is_alive() {
            continue;
        }
        if cand.death_state().map(|d| d.is_dead()).unwrap_or(true) {
            continue;
        }
        let Ok(pos) = cand.position() else { continue };
        if (pos.z - p2_pos.z).abs() > 2.0 {
            continue;
        }
        if !melee_reachable(p2_pos, fwd, pos) {
            continue;
        }
        let d = pos.distance(p2_pos);
        if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            best = Some((d, cand));
        }
    }
    best.map(|(_, p)| p)
}

/// Whether a ped at `pos` is in P2's melee reach: in front within the cone, or right beside P2.
fn melee_reachable(p2_pos: Vec3, fwd: Vec3, pos: Vec3) -> bool {
    let to = Vec3::new(pos.x - p2_pos.x, pos.y - p2_pos.y, 0.0);
    let d = to.length();
    if d > MELEE_STRIKE_RADIUS_M {
        return false;
    }
    if d < 1.2 {
        return true;
    }
    (to * (1.0 / d)).dot(fwd) >= MELEE_CONE_MIN_DOT
}

/// Test hook diagnostics (only with `p2_test_input`): what P2's ped is doing, twice a second.
fn log_p2_diag(g: &Game<'_>, st: &mut State, p2: &Ped<'_>, p2_pos: Vec3, c: &P2Controls) {
    let status = |k: TaskKind| -> &'static str {
        match p2.task_of(k).map(|t| t.status(g)) {
            Ok(viper::TaskStatus::Running) => "run",
            Ok(viper::TaskStatus::Waiting) => "wait",
            Ok(viper::TaskStatus::Paused) => "PAUSED",
            Ok(viper::TaskStatus::Done) => "-",
            _ => "?",
        }
    };
    let speed = p2.entity().speed().unwrap_or(-1.0);
    let heading = p2.heading().unwrap_or(0.0);
    let weapon = p2.weapon_in_hand().ok().flatten().map(|w| w.hash()).unwrap_or(0);
    let fired = p2.last_fired_ms().unwrap_or(0);
    viper::log!(
        "couch-coop: diag ticks={} pos=({:.2},{:.2},{:.2}) speed={:.2} heading={:.1} stick=({:.2},{:.2}) lt={:.2} rt={:.2} goto={} still={} fight={} order={} melee={} weapon={:#x} last_fired={} fire_orders={} gun={} gun_task={} hp={}",
        st.ticks,
        p2_pos.x,
        p2_pos.y,
        p2_pos.z,
        speed,
        heading.to_degrees(),
        c.move_x,
        c.move_y,
        c.lt,
        c.rt,
        status(TaskKind::GO_TO),
        status(TaskKind::STAND_STILL),
        status(TaskKind::FIGHT),
        st.move_order.is_some(),
        st.melee_until_ms != 0,
        weapon,
        fired,
        st.fire_orders,
        st.gun_state,
        p2.has_gun_task().unwrap_or(false),
        p2.health().unwrap_or(-1),
    );
    st.ticks = 0;
    viper::log!(
        "couch-coop: pads gi={:?} p1={:?} src={:?} claimed={:?} ambiguous={} wanted={} p1_block={:?} blocked_reads={}",
        st.pads.gi_devices.iter().map(|d| d.1).collect::<Vec<_>>(),
        st.pads.p1_devices.as_ref().map(|v| v.len()),
        st.pad_source,
        st.claimed,
        st.auto_ambiguous,
        g.player().and_then(|p| p.wanted_level()).unwrap_or(99),
        st.last_p1_block_target,
        pads::p1_block_neutralized_count(),
    );
}

// ---------------------------------------------------------------------------
// Standardized Mod Menu (`m.mod_menu(...)`)
// ---------------------------------------------------------------------------

struct CoopMenu {
    state: Rc<RefCell<State>>,
}

impl CoopMenu {
    fn new(state: Rc<RefCell<State>>) -> Self {
        Self { state }
    }

    fn build_rows(st: &State) -> Vec<Row> {
        vec![
            Row::toggle("Couch Co-op", st.active)
                .description("Start or stop 2-player local co-op (also Alt+C or P2 Start button)."),
            Row::action("P2 Input")
                .detail(st.input_mode.label(&st.pads))
                .description("Auto works with 2 pads OR 1 pad + Keyboard & Mouse. Cycles connected pads and Keyboard (IJKL)."),
            Row::action("Block P2 Pad from P1")
                .detail(st.p1_block_detail())
                .description("For Keyboard & Mouse + 1 Controller (or 2 pads sharing P1): stops P2's controller from moving P1 while keeping K&M and P1's own pad working. Leave P2 Input on Auto or Controller #1."),
            Row::action("Camera Mode")
                .detail(st.camera_mode.label())
                .description("Dynamic Shared frames both players San Andreas-style; Follow P1 keeps native cam."),
            Row::action("P2 Health")
                .detail(st.health_mode.label())
                .description("Auto-Revive resurrects P2 when downed/dead; Invincible grants full damage immunity."),
            Row::toggle("Friendly Fire", st.friendly_fire)
                .description("Off protects P1 and P2 from hurting each other."),
            Row::toggle("Auto-Board P1 Vehicle", st.auto_board)
                .description("Automatically have P2 enter/exit your vehicle when you get in or out."),
            Row::action("Max Tether Distance")
                .detail(format!("{:.0} m", st.tether_distance()))
                .description("Maximum separation before P2 automatically regroups next to Player 1."),
            Row::action("Cycle P2 Weapon")
                .detail(st.weapon_slot.label())
                .description("Cycle Player 2's weapon loadout (also RB / R1 on Controller #2 or P on Keyboard)."),
            Row::action("Teleport P2 to P1")
                .detail("Regroup")
                .description("Instantly bring Player 2 next to you or into your vehicle (also LB / L1 or H)."),
            Row::action("Status")
                .detail(st.status_summary())
                .description("Live Player 2 input connection, character, and separation distance."),
        ]
    }

    fn refresh(menu: &mut Menu, st: &State) {
        if let Some(page) = menu.page_mut() {
            if page.id == PAGE_MAIN {
                let sel = page.selected();
                page.set_rows(Self::build_rows(st));
                page.select(sel);
            }
        }
    }
}

impl MenuHandler for CoopMenu {
    fn open(&mut self, g: &Game) -> Result<Page> {
        let mut st = self.state.borrow_mut();
        refresh_connected_sources(&mut st, g.now_ms());
        Ok(Page::new(
            PAGE_MAIN,
            format!("Couch Co-op v{MOD_VERSION}"),
            Self::build_rows(&st),
        ))
    }

    fn event(&mut self, g: &Game, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Toggled { page: PAGE_MAIN, row, on } => {
                let mut st = self.state.borrow_mut();
                match row {
                    ROW_COOP_ACTIVE => {
                        if on {
                            start_coop(g, &mut st)?;
                        } else {
                            stop_coop(g, &mut st, false, false);
                        }
                    }
                    ROW_FRIENDLY_FIRE => {
                        st.friendly_fire = on;
                        if let Some(h) = st.p2_handle {
                            if let Some(p2) = g.ped_from_handle(h) {
                                apply_p2_health_mode(&p2, st.health_mode, st.friendly_fire);
                            }
                        }
                        st.save_settings(g);
                    }
                    ROW_AUTO_BOARD => {
                        st.auto_board = on;
                        st.save_settings(g);
                    }
                    _ => {}
                }
                Self::refresh(menu, &st);
            }
            Event::Selected { page: PAGE_MAIN, row } => {
                let mut st = self.state.borrow_mut();
                match row {
                    ROW_P2_INPUT => {
                        let now = g.now_ms();
                        refresh_connected_sources(&mut st, now);
                        st.input_mode = st.input_mode.next_connected(&st.connected_sources);
                        st.edges.reset();
                        st.pad_source = None;
                        st.claimed = None;
                        st.last_p2_source = None;
                        st.last_p2_connected = false;
                        match st.input_mode {
                            P2InputMode::Keyboard => {
                                st.last_p2_connected = true;
                            }
                            P2InputMode::Device(src) => {
                                if st.pads.read(src).is_some() {
                                    st.last_p2_connected = true;
                                    st.last_p2_source = Some(src);
                                }
                            }
                            P2InputMode::Auto => {
                                let c = read_auto(&mut st, now);
                                st.last_p2_connected = c.connected;
                                st.last_p2_source = c.source;
                            }
                        }
                        viper::log!(
                            "couch-coop: P2 Input -> {} ({:?})",
                            st.input_mode.label(&st.pads),
                            st.input_mode
                        );
                        sync_p1_block(&mut st, true);
                        st.save_settings(g);
                    }
                    ROW_BLOCK_P2_FROM_P1 => {
                        st.block_p2_from_p1 = !st.block_p2_from_p1;
                        st.toml_block_p2_from_p1 = Some(st.block_p2_from_p1);
                        viper::log!(
                            "couch-coop: Block P2 Pad from P1 -> {}",
                            if st.block_p2_from_p1 { "On" } else { "Off" }
                        );
                        if st.block_p2_from_p1 && pads::install_p1_block_hook() == HookInstall::Failed {
                            let _ = g.notify("Block P2 Pad from P1 isn't supported on this game build.");
                        }
                        sync_p1_block(&mut st, true);
                        st.save_settings(g);
                    }
                    ROW_CAMERA_MODE => {
                        st.camera_mode = st.camera_mode.toggle();
                        if st.camera_mode == CameraMode::FollowP1 {
                            release_shared_camera(g, &mut st, CAM_BLEND_OUT_MS);
                        }
                        st.save_settings(g);
                    }
                    ROW_HEALTH_MODE => {
                        st.health_mode = st.health_mode.next();
                        st.p2_applied_proofs = false;
                        if let Some(h) = st.p2_handle {
                            if let Some(p2) = g.ped_from_handle(h) {
                                apply_p2_health_mode(&p2, st.health_mode, st.friendly_fire);
                                st.p2_applied_proofs = st.health_mode == HealthMode::Invincible;
                            }
                        }
                        st.save_settings(g);
                    }
                    ROW_TETHER_DIST => {
                        st.tether_idx = (st.tether_idx + 1) % TETHER_PRESETS_M.len();
                        st.save_settings(g);
                    }
                    ROW_CYCLE_WEAPON => {
                        st.weapon_slot = st.weapon_slot.next();
                        if let Some(h) = st.p2_handle {
                            if let Some(p2) = g.ped_from_handle(h) {
                                equip_p2_weapon_slot(g, &p2, st.weapon_slot, true);
                            }
                        }
                    }
                    ROW_TELEPORT_P2 => {
                        if let (Ok(p1), Some(h)) = (g.player(), st.p2_handle) {
                            if let Some(p2) = g.ped_from_handle(h) {
                                teleport_p2_to_p1(g, &p1, &p2, true);
                            }
                        } else if !st.active {
                            let _ = g.notify("Start Couch Co-op first.");
                        }
                    }
                    ROW_STATUS => {}
                    _ => {}
                }
                Self::refresh(menu, &st);
            }
            _ => {}
        }
        Ok(())
    }

    fn tick(&mut self, g: &Game, menu: &mut Menu) {
        let mut st = self.state.borrow_mut();
        let now = g.now_ms();
        if now.saturating_sub(st.last_menu_refresh_ms) >= MENU_REFRESH_MS {
            st.last_menu_refresh_ms = now;
            Self::refresh(menu, &st);
        }
    }
}

// ---------------------------------------------------------------------------
// Mod Registration
// ---------------------------------------------------------------------------

fn register(m: &mut Mod) {
    let state = Rc::new(RefCell::new(State::new()));

    // Standardized Mod Menu (VIper Launcher auto-assigns a free F5-F12 key).
    m.mod_menu(CoopMenu::new(state.clone()));

    // Toggle Co-op action (unbound in code; `Alt+C` auto-seeded into `mods/viper_couch_coop.toml`).
    let st_toggle = state.clone();
    m.action("toggle_coop", Key::None, move |g| {
        let mut st = st_toggle.borrow_mut();
        if st.active {
            stop_coop(g, &mut st, false, false);
            Ok(())
        } else {
            start_coop(g, &mut st)
        }
    });

    // Startup: seed TOML keybind, load persisted settings, and start 30 Hz poll/control loop.
    // Off-by-default test hook: `[mod] p2_test_input = true` drives Player 2 from
    // `mods\viper_couch_coop.p2pad` and logs what P2's ped does.
    {
        let mut st = state.borrow_mut();
        st.test_input = m.setting_bool("p2_test_input").unwrap_or(false);
        st.toml_block_p2_from_p1 = m.setting_bool("block_p2_from_p1");
    }

    let st_start = state.clone();
    m.on_start(move |g| {
        ensure_launcher_keybindings_seeded();
        {
            let mut st = st_start.borrow_mut();
            st.load_settings(g);
            if st.block_p2_from_p1 {
                let _ = pads::install_p1_block_hook();
            }
            if let Some(old) = st.tick_task.take() {
                g.cancel(old);
            }
        }
        let st_loop = st_start.clone();
        let task = g.every(TICK_MS, move |g| {
            let mut st = st_loop.borrow_mut();
            let _ = coop_tick(g, &mut st);
            Ok(Flow::Continue)
        });
        st_start.borrow_mut().tick_task = Some(task);
        viper::log!("couch-coop v{MOD_VERSION} ready");
        Ok(())
    });

    // Hot-reload / shutdown cleanup: release cam, remove blip, delete spawned P2 ped, restore hook.
    m.on_unload(move |g| {
        let mut st = state.borrow_mut();
        if let Some(task) = st.tick_task.take() {
            g.cancel(task);
        }
        stop_coop(g, &mut st, true, true);
        pads::uninstall_p1_block_hook();
        Ok(())
    });
}

// ---------------------------------------------------------------------------
// Host Unit Tests (`cargo test --lib --target aarch64-apple-darwin`)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use core::f32::consts::{FRAC_PI_2, PI};

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn shared_camera_midpoint_pullback_and_smoothing() {
        let p1 = Vec3::new(0.0, 0.0, 10.0);
        let p2 = Vec3::new(10.0, 0.0, 10.0); // 10m apart

        let frame = compute_shared_camera(p1, p2, 0.0, None, None, 0.033);
        // Midpoint is (5, 0, 11.15)
        assert!(approx(frame.target.x, 5.0, 1e-4));
        assert!(approx(frame.target.y, 0.0, 1e-4));
        assert!(approx(frame.target.z, 11.15, 1e-4));
        assert!(approx(frame.separation, 10.0, 1e-4));

        // Facing north (yaw = 0 -> fwd = (0, 1, 0)), camera should sit south of midpoint (-Y) and elevated (+Z).
        let expected_pullback = (5.5f32 + 10.0 * 0.85).clamp(CAM_MIN_PULLBACK_M, CAM_MAX_PULLBACK_M);
        let expected_height = (2.2f32 + 10.0 * 0.35).clamp(CAM_MIN_HEIGHT_M, CAM_MAX_HEIGHT_M);
        assert!(approx(frame.position.x, 5.0, 1e-4));
        assert!(approx(frame.position.y, -expected_pullback, 1e-4));
        assert!(approx(frame.position.z, 11.15 + expected_height, 1e-4));
        assert!(frame.fov > CAM_BASE_FOV && frame.fov <= CAM_MAX_FOV);

        // Extreme separation clamps cleanly to CAM_MAX_PULLBACK_M / CAM_MAX_HEIGHT_M / CAM_MAX_FOV.
        let far = compute_shared_camera(p1, Vec3::new(200.0, 0.0, 10.0), 0.0, None, None, 0.033);
        assert!(approx(far.position.y, -CAM_MAX_PULLBACK_M, 1e-4));
        assert!(approx(far.position.z, 11.15 + CAM_MAX_HEIGHT_M, 1e-4));
        assert!(approx(far.fov, CAM_MAX_FOV, 1e-4));

        // Smoothing moves partway from prev_pos toward new desired_pos.
        let next = compute_shared_camera(
            Vec3::new(0.0, 10.0, 10.0),
            Vec3::new(10.0, 10.0, 10.0),
            0.0,
            Some(frame.position),
            Some(frame.target),
            0.033,
        );
        assert!(next.target.y > frame.target.y && next.target.y < 10.0);
    }

    #[test]
    fn shared_camera_hysteresis_and_overrides() {
        // Off -> engages only at >= CAM_ENGAGE_SEP_M
        assert!(!should_shared_cam_be_active(CameraMode::DynamicShared, false, 4.0, false, false, false));
        assert!(should_shared_cam_be_active(CameraMode::DynamicShared, false, 5.0, false, false, false));
        // On -> stays active down to CAM_DISENGAGE_SEP_M
        assert!(should_shared_cam_be_active(CameraMode::DynamicShared, true, 3.5, false, false, false));
        assert!(!should_shared_cam_be_active(CameraMode::DynamicShared, true, 2.8, false, false, false));
        // Disengages in same vehicle, while P1 aims, in FollowP1 mode, or when menu is open.
        assert!(!should_shared_cam_be_active(CameraMode::DynamicShared, true, 12.0, true, false, false));
        assert!(!should_shared_cam_be_active(CameraMode::DynamicShared, true, 12.0, false, true, false));
        assert!(!should_shared_cam_be_active(CameraMode::DynamicShared, true, 12.0, false, false, true));
        assert!(!should_shared_cam_be_active(CameraMode::FollowP1, false, 20.0, false, false, false));
    }

    #[test]
    fn stick_to_world_move_conversion_and_gaits() {
        // Zero stick -> None
        assert!(stick_to_world_move(0.0, 0.0, 0.0, false).is_none());

        // Camera facing north (yaw = 0): push stick up -> +Y north (heading 0)
        let (v, h, gait) = stick_to_world_move(0.0, 0.3, 0.0, false).unwrap();
        assert!(approx(v.x, 0.0, 1e-4) && approx(v.y, 0.3, 1e-4));
        assert!(approx(h, 0.0, 1e-4));
        assert_eq!(gait, Gait::Walk);

        // Moderate stick -> Run; sprint_held overrides to Sprint
        let (_, _, gait_run) = stick_to_world_move(0.0, 0.65, 0.0, false).unwrap();
        assert_eq!(gait_run, Gait::Run);
        let (_, _, gait_sprint) = stick_to_world_move(0.0, 0.3, 0.0, true).unwrap();
        assert_eq!(gait_sprint, Gait::Sprint);

        // Camera facing west (yaw = +PI/2): stick up -> west (-X), stick right -> north (+Y)
        let (v_fwd, h_fwd, _) = stick_to_world_move(0.0, 1.0, FRAC_PI_2, false).unwrap();
        assert!(approx(v_fwd.x, -1.0, 1e-4) && approx(v_fwd.y, 0.0, 1e-4));
        assert!(approx(h_fwd, FRAC_PI_2, 1e-4));

        let (v_right, h_right, _) = stick_to_world_move(1.0, 0.0, FRAC_PI_2, false).unwrap();
        assert!(approx(v_right.x, 0.0, 1e-4) && approx(v_right.y, 1.0, 1e-4));
        assert!(approx(h_right, 0.0, 1e-4));
    }

    #[test]
    fn tether_leash_clamping() {
        let p1 = Vec3::new(10.0, 20.0, 5.0);
        // Within 40m -> no regroup
        assert!(evaluate_tether_regroup(p1, 0.0, Vec3::new(10.0, 50.0, 5.0), 40.0).is_none());
        // Beyond 40m -> regroups 2.5m behind P1 (P1 facing north -> y - 2.5)
        let dest = evaluate_tether_regroup(p1, 0.0, Vec3::new(10.0, 70.0, 5.0), 40.0).unwrap();
        assert!(approx(dest.x, 10.0, 1e-4));
        assert!(approx(dest.y, 17.5, 1e-4));
        assert!(approx(dest.z, 5.0, 1e-4));

        // P1 facing south (PI) -> behind is +Y
        let dest_south = evaluate_tether_regroup(p1, PI, Vec3::new(100.0, 20.0, 5.0), 25.0).unwrap();
        assert!(approx(dest_south.x, 10.0, 1e-3));
        assert!(approx(dest_south.y, 22.5, 1e-3));
    }

    #[test]
    fn xinput_deadzone_triggers_and_edge_detection() {
        // Inside deadzone -> (0, 0)
        assert_eq!(apply_stick_deadzone(5000, -4000, LEFT_STICK_DEADZONE), (0.0, 0.0));
        // Full deflection -> (1, 0)
        let (x, y) = apply_stick_deadzone(32767, 0, LEFT_STICK_DEADZONE);
        assert!(approx(x, 1.0, 1e-3) && approx(y, 0.0, 1e-4));
        // Triggers
        assert_eq!(normalize_trigger(0, TRIGGER_THRESHOLD), 0.0);
        assert_eq!(normalize_trigger(TRIGGER_THRESHOLD, TRIGGER_THRESHOLD), 0.0);
        assert!(approx(normalize_trigger(255, TRIGGER_THRESHOLD), 1.0, 1e-4));

        // XInput gamepad mapping + edge tracker
        let pad = XInputGamepad {
            buttons: BTN_START | BTN_Y | BTN_RB | BTN_A,
            left_trigger: 0,
            right_trigger: 255,
            thumb_lx: 0,
            thumb_ly: 32767,
            thumb_rx: 0,
            thumb_ry: 0,
        };
        let c = controls_from_pad(&pad, Some(Source::XInput(1)));
        assert!(c.connected && c.source == Some(Source::XInput(1)));
        assert!(c.sprint_held);
        assert!(approx(c.rt, 1.0, 1e-4));
        assert!(approx(c.move_y, 1.0, 1e-3));

        let mut tracker = EdgeTracker::default();
        let r1 = tracker.update(c.edge_bits);
        assert_eq!(r1, EDGE_START | EDGE_VEHICLE | EDGE_CYCLE_WEAPON);
        // Holding same buttons emits no new rising edges
        assert_eq!(tracker.update(c.edge_bits), 0);
        // Release Start, press LB -> only EDGE_REGROUP fires
        let next_bits = (c.edge_bits & !EDGE_START) | EDGE_REGROUP;
        assert_eq!(tracker.update(next_bits), EDGE_REGROUP);
    }

    #[test]
    fn input_modes_keep_old_settings_and_round_trip() {
        // 0.1.x stored 0 Auto, 1-3 XInput controllers 2-4, 4 Keyboard.
        assert_eq!(P2InputMode::from_idx(0), P2InputMode::Auto);
        assert_eq!(P2InputMode::from_idx(1), P2InputMode::Device(Source::XInput(1)));
        assert_eq!(P2InputMode::from_idx(3), P2InputMode::Device(Source::XInput(3)));
        assert_eq!(P2InputMode::from_idx(4), P2InputMode::Keyboard);
        assert_eq!(P2InputMode::from_idx(99), P2InputMode::Auto);
        for m in P2InputMode::ALL {
            assert_eq!(P2InputMode::from_idx(m.as_idx()), m, "{m:?}");
        }
        let mut m = P2InputMode::Auto;
        for _ in 0..P2InputMode::ALL.len() {
            m = m.next();
        }
        assert_eq!(m, P2InputMode::Auto, "cycles through every mode");
    }

    #[test]
    fn test_pad_file_maps_like_a_real_pad() {
        let pad = parse_test_pad("ly=1 rx=-0.5 rt=1 b lb junk=3 zz");
        assert_eq!(pad.thumb_ly, 32767);
        assert_eq!(pad.thumb_rx, -16383);
        assert_eq!(pad.right_trigger, 255);
        assert_eq!(pad.left_trigger, 0);
        assert_eq!(pad.buttons, BTN_B | BTN_LB);
        let c = controls_from_pad(&pad, None);
        assert!(approx(c.move_y, 1.0, 1e-3) && approx(c.rt, 1.0, 1e-4));
        assert_eq!(c.edge_bits, EDGE_CROUCH_MELEE | EDGE_REGROUP);
        assert_eq!(parse_test_pad(""), XInputGamepad::default());
    }

    #[test]
    fn move_order_kept_while_the_stick_holds_its_direction() {
        let here = Vec3::new(0.0, 0.0, 0.0);
        let order = MoveOrder { heading: 0.0, gait: Gait::Run, target: Vec3::new(0.0, 12.0, 0.0), at_ms: 1_000 };
        // Nothing yet, or the game dropped it -> new order.
        assert!(move_order_stale(None, 0.0, Gait::Run, here, false, 1_000));
        assert!(move_order_stale(Some(&order), 0.0, Gait::Run, here, false, 1_100));
        // Same direction (small wobble), same gait, far from the point -> kept.
        assert!(!move_order_stale(Some(&order), 0.1, Gait::Run, here, true, 1_100));
        // Turned past the threshold, or a new gait -> new order.
        assert!(move_order_stale(Some(&order), 0.4, Gait::Run, here, true, 1_100));
        assert!(move_order_stale(Some(&order), 0.0, Gait::Sprint, here, true, 1_100));
        // Close to the point, or old -> new order.
        assert!(move_order_stale(Some(&order), 0.0, Gait::Run, Vec3::new(0.0, 8.0, 0.0), true, 1_100));
        assert!(move_order_stale(Some(&order), 0.0, Gait::Run, here, true, 1_000 + MOVE_REFRESH_MS));
        // Wrap-around: 359 deg vs 1 deg is a small turn.
        let north = MoveOrder { heading: 6.2, ..order };
        assert!(!move_order_stale(Some(&north), 0.02, Gait::Run, here, true, 1_100));
    }

    #[test]
    fn p2_driving_steers_and_scales_speed() {
        let pos = Vec3::new(0.0, 0.0, 0.0);
        // Straight ahead (north), full trigger.
        let (t, v) = drive_order(pos, 0.0, 0.0, 1.0);
        assert!(approx(t.x, 0.0, 1e-3) && approx(t.y, DRIVE_AHEAD_M, 1e-3));
        assert!(approx(v, DRIVE_MAX_SPEED, 1e-4));
        // Stick right turns the point to the right (east, +x) when heading north.
        let (t, v) = drive_order(pos, 0.0, 1.0, 0.0);
        assert!(t.x > 10.0);
        assert!(approx(v, DRIVE_MIN_SPEED, 1e-4));
        // Small wobbles stay in one step.
        assert_eq!(drive_steer_bucket(0.03), drive_steer_bucket(-0.03));
        assert!(drive_steer_bucket(0.5) > 0.4);
    }

    #[test]
    fn melee_reach_is_in_front_or_right_beside() {
        let p2 = Vec3::new(0.0, 0.0, 0.0);
        let fwd = math::forward(0.0); // north
        assert!(melee_reachable(p2, fwd, Vec3::new(0.0, 2.5, 0.0)));
        assert!(!melee_reachable(p2, fwd, Vec3::new(0.0, -2.5, 0.0))); // behind
        assert!(melee_reachable(p2, fwd, Vec3::new(0.0, -1.0, 0.0))); // touching
        assert!(!melee_reachable(p2, fwd, Vec3::new(0.0, 4.0, 0.0))); // too far
    }

    #[test]
    fn toml_keybind_seeding_preserves_user_rebinds() {
        // Empty config gets seeded with Alt+C
        let seeded = seed_missing_keybindings_toml("").expect("should seed");
        let (cfg, _) = Config::parse(&seeded);
        assert_eq!(cfg.get("keys.toggle_coop"), Some("Alt+C"));

        // Existing user rebind is NEVER overwritten
        let user_toml = "[keys]\nmenu = \"F7\"\ntoggle_coop = \"Ctrl+K\"\n";
        assert!(seed_missing_keybindings_toml(user_toml).is_none());

        // Existing menu binding without toggle_coop gets toggle_coop added while keeping menu
        let partial = "[keys]\nmenu = \"F7\"\n";
        let updated = seed_missing_keybindings_toml(partial).expect("should seed missing key");
        let (cfg2, _) = Config::parse(&updated);
        assert_eq!(cfg2.get("keys.menu"), Some("F7"));
        assert_eq!(cfg2.get("keys.toggle_coop"), Some("Alt+C"));
    }

    #[test]
    fn block_p2_from_p1_toml_persistence_and_precedence() {
        assert_eq!(parse_block_p2_from_toml(""), None);
        let initial = "[keys]\ntoggle_coop = \"Alt+C\"\n[mod]\np2_test_input = true\n";
        let on_toml = write_block_p2_to_toml(initial, true);
        assert_eq!(parse_block_p2_from_toml(&on_toml), Some(true));
        let (cfg, _) = Config::parse(&on_toml);
        assert_eq!(cfg.get("keys.toggle_coop"), Some("Alt+C"));
        assert_eq!(cfg.get_bool("mod.p2_test_input"), Some(Ok(true)));

        let off_toml = write_block_p2_to_toml(&on_toml, false);
        assert_eq!(parse_block_p2_from_toml(&off_toml), Some(false));

        // Precedence: TOML overrides store, otherwise store wins, default false.
        assert!(!resolve_block_p2_setting(None, None));
        assert!(resolve_block_p2_setting(None, Some(true)));
        assert!(!resolve_block_p2_setting(Some(false), Some(true)));
        assert!(resolve_block_p2_setting(Some(true), Some(false)));
    }

    #[test]
    fn effective_p2_source_and_state_transition_matrix() {
        // Keyboard mode never yields a pad source to suppress.
        assert_eq!(
            effective_p2_source(
                P2InputMode::Keyboard,
                Some(Source::GameInput(0)),
                Some(Source::GameInput(0)),
                Some(Source::GameInput(0)),
            ),
            None,
        );
        // Explicit Device mode always yields that device even across dropped reads.
        assert_eq!(
            effective_p2_source(P2InputMode::Device(Source::GameInput(1)), None, None, None),
            Some(Source::GameInput(1)),
        );
        // Auto mode uses live -> claimed -> sticky so wireless dropped frames don't flicker.
        assert_eq!(
            effective_p2_source(
                P2InputMode::Auto,
                None,
                Some(Source::GameInput(0)),
                None,
            ),
            Some(Source::GameInput(0)),
        );
        assert_eq!(
            effective_p2_source(
                P2InputMode::Auto,
                None,
                Some(Source::GameInput(0)),
                Some(Source::GameInput(1)),
            ),
            Some(Source::GameInput(1)),
        );

        // End-to-end state transitions via State::status_summary and resolve_suppress_target.
        let mut st = State::new();
        st.block_p2_from_p1 = true;
        st.pads.gi_devices.push((0xCAFE, pads::Make::Xbox));
        st.pads.p1_devices = Some(vec![0xCAFE]);
        st.pads.last_controller_count = 1;
        st.pad_source = Some(Source::GameInput(0));
        st.last_p2_connected = true;
        st.last_p2_source = Some(Source::GameInput(0));

        // Co-op inactive -> no suppression.
        sync_p1_block(&mut st, false);
        assert_eq!(st.last_p1_block_target, SuppressTarget::None);

        // Co-op active, menu closed -> 1-controller K&M + 1 Pad uses AllUser0 and shows tag in status.
        st.active = true;
        sync_p1_block(&mut st, false);
        assert_eq!(st.last_p1_block_target, SuppressTarget::AllUser0);
        assert!(st.status_summary().contains("P1 blocked"));
        assert_eq!(st.p1_block_detail(), "On (blocking Controller #1 (Xbox))");

        // Menu opens -> immediately releases live suppression so menus work cleanly, while UI
        // preview still tells the player it will block Controller #1 once the menu closes.
        sync_p1_block(&mut st, true);
        assert_eq!(st.last_p1_block_target, SuppressTarget::None);
        assert_eq!(st.p1_block_detail(), "On (blocking Controller #1 (Xbox))");

        // Menu closes -> re-engages suppression.
        sync_p1_block(&mut st, false);
        assert_eq!(st.last_p1_block_target, SuppressTarget::AllUser0);

        // Switch P2 to Keyboard (IJKL) while Co-op stays active -> releases suppression immediately.
        st.input_mode = P2InputMode::Keyboard;
        st.last_p2_source = None;
        sync_p1_block(&mut st, false);
        assert_eq!(st.last_p1_block_target, SuppressTarget::None);
        assert_eq!(st.p1_block_detail(), "On (P2 is Keyboard)");

        // Dynamically switch P2 back to Controller #1 without restarting Co-op -> re-engages immediately!
        st.input_mode = P2InputMode::Device(Source::GameInput(0));
        st.last_p2_source = Some(Source::GameInput(0));
        sync_p1_block(&mut st, false);
        assert_eq!(st.last_p1_block_target, SuppressTarget::AllUser0);
        assert_eq!(st.p1_block_detail(), "On (blocking Controller #1 (Xbox))");

        // Add a 2nd controller merged into User 0: switches to exact Device(ptr) isolation for P2 only!
        st.pads.gi_devices.push((0xBEEF, pads::Make::PlayStation));
        st.pads.p1_devices = Some(vec![0xCAFE, 0xBEEF]);
        st.pads.last_controller_count = 2;
        st.input_mode = P2InputMode::Device(Source::GameInput(1));
        st.last_p2_source = Some(Source::GameInput(1));
        sync_p1_block(&mut st, false);
        assert_eq!(st.last_p1_block_target, SuppressTarget::Device(0xBEEF));
        assert_eq!(st.p1_block_detail(), "On (blocking Controller #2 (PlayStation))");

        // Switch back to Auto with XInput(0) selected on a 1-pad K&M setup (Vodka / Moonlight):
        // suppression uses AllUser0 and detail names XInput controller 1 clearly.
        st.input_mode = P2InputMode::Auto;
        st.pad_source = Some(Source::XInput(0));
        st.last_p2_source = Some(Source::XInput(0));
        st.pads.gi_devices.truncate(1);
        st.pads.p1_devices = Some(vec![0xCAFE]);
        st.pads.last_controller_count = 1;
        sync_p1_block(&mut st, false);
        assert_eq!(st.last_p1_block_target, SuppressTarget::AllUser0);
        assert_eq!(st.p1_block_detail(), "On (blocking XInput controller 1)");

        // Disable toggle -> stays released and shows Off.
        st.block_p2_from_p1 = false;
        sync_p1_block(&mut st, false);
        assert_eq!(st.last_p1_block_target, SuppressTarget::None);
        assert_eq!(st.p1_block_detail(), "Off");
    }

    #[test]
    fn p2_input_connected_only_cycling_skips_disconnected_slots() {
        // No controllers connected -> cycles only Auto <-> Keyboard.
        assert_eq!(
            P2InputMode::available_modes(P2InputMode::Auto, &[]),
            vec![P2InputMode::Auto, P2InputMode::Keyboard],
        );
        assert_eq!(P2InputMode::Auto.next_connected(&[]), P2InputMode::Keyboard);
        assert_eq!(P2InputMode::Keyboard.next_connected(&[]), P2InputMode::Auto);

        // Single GameInput controller (Anna's Switch Pro / Moonlight + K&M setup): only 3 entries!
        let one_pad = [Source::GameInput(0)];
        assert_eq!(
            P2InputMode::available_modes(P2InputMode::Auto, &one_pad),
            vec![
                P2InputMode::Auto,
                P2InputMode::Device(Source::GameInput(0)),
                P2InputMode::Keyboard,
            ],
        );
        let m1 = P2InputMode::Auto.next_connected(&one_pad);
        assert_eq!(m1, P2InputMode::Device(Source::GameInput(0)));
        let m2 = m1.next_connected(&one_pad);
        assert_eq!(m2, P2InputMode::Keyboard);
        let m3 = m2.next_connected(&one_pad);
        assert_eq!(m3, P2InputMode::Auto);

        // Saved disconnected slot moves cleanly to Keyboard -> Auto and never revisits the disconnected slot.
        let saved_dead = P2InputMode::Device(Source::GameUser(2));
        let next = saved_dead.next_connected(&one_pad);
        assert_eq!(next, P2InputMode::Keyboard);
        assert!(!P2InputMode::available_modes(next, &one_pad).contains(&saved_dead));

        // Auto label makes 1-pad K&M support explicit.
        let pads = Pads::new();
        assert!(P2InputMode::Auto.label(&pads).contains("K&M"));
    }
}
