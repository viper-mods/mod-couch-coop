//! Player 2's melee: the game's own melee task, given directly.
//!
//! The game has commands that put a ped straight into melee against a target (the scripts' "put
//! directly into melee"). In this build they take one argument, a pointer to an argument block that
//! the handler copies (`MeleeArgs_Copy` `0x037C_0750`, 68 bytes) before building the melee task
//! (type 137, `TaskT137_Ctor` `0x00A5_2430`, via `MeleeTask_Build` `0x044D_FCE0`) and giving it to
//! the ped as a scripted task (`GivePedScriptedTask` `0x01A5_F680`).
//!
//! The block: ped handle (`+0`), target handle (`+16`), three flag bytes (`+32..+34`), a melee
//! action hash (`+36`, 0 = let the task choose), a `u32` (`+40`), two floats copied into the task
//! (`+44`, `+48`), a `u32` (`+60`, only read without an action hash) and flags (`+64`).

use viper::{Game, Ped, Result, ScriptHandle};
use viper_rt::command::Args;

/// `(MeleeArgs*)`: puts a ped directly into melee (handler `0x044C_7DD0`, builder `0x044D_FC50`,
/// scripted task id 159). Sets a flag of its own when the target is a ped.
pub const NATIVE_PUT_DIRECTLY_INTO_MELEE: u64 = 0x7890_01C6_E393_2EB5;
/// `(Handle ped, i32 task type) -> bool`: whether the ped runs a task of that type.
pub const NATIVE_GET_IS_TASK_ACTIVE: u64 = 0x3855_BEAA_4F89_FCCE;
/// The melee task types (`CTaskMelee` 132 / 137, `CTaskMeleeAction` 133).
pub const MELEE_TASK_TYPES: [i32; 3] = [137, 132, 133];

/// The 68-byte argument block, 16-aligned like the game's own.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeleeArgs {
    pub ped: [u64; 2],
    pub target: [u64; 2],
    pub flags_a: u8,
    pub flags_b: u8,
    /// 0: the task gets its "allow the ped to leave" flag; 1: not.
    pub flags_c: u8,
    pub _pad: u8,
    pub action: u32,
    pub combat_flags: u32,
    pub blend_in: f32,
    pub time_in_melee: f32,
    pub _rest: [u32; 2],
    pub fallback: u32,
    pub flags: u32,
    pub _tail: [u32; 3],
}

impl MeleeArgs {
    pub fn new(ped: ScriptHandle, target: ScriptHandle) -> Self {
        Self {
            ped: ped.0,
            target: target.0,
            flags_a: 0,
            flags_b: 0,
            flags_c: 0,
            _pad: 0,
            action: 0,
            combat_flags: 0,
            blend_in: 0.25,
            time_in_melee: -1.0,
            _rest: [0; 2],
            fallback: 0,
            flags: 0,
            _tail: [0; 3],
        }
    }
}

/// Puts `ped` into melee against `target` (the game's melee task picks the strikes). `Ok(false)`:
/// the game has no such command in this build.
pub fn put_into_melee(g: &Game<'_>, ped: &Ped<'_>, target: &Ped<'_>) -> Result<bool> {
    let block = MeleeArgs::new(ped.handle()?, target.handle()?);
    let mut a = Args::new();
    a.ptr(&block as *const MeleeArgs);
    // SAFETY: the handler reads one argument, a pointer to the block above, which outlives the call.
    let r = unsafe { g.call_by_hash(NATIVE_PUT_DIRECTLY_INTO_MELEE, &a, 0) };
    Ok(r.is_some())
}

/// Whether `ped` runs one of the game's melee tasks.
pub fn in_melee(g: &Game<'_>, ped: &Ped<'_>) -> bool {
    let Ok(h) = ped.handle() else { return false };
    MELEE_TASK_TYPES.iter().any(|&t| {
        let mut a = Args::new();
        a.handle(h).i32(t);
        // SAFETY: (Handle ped, i32 task type) -> bool.
        unsafe { g.call_by_hash(NATIVE_GET_IS_TASK_ACTIVE, &a, 1) }.is_some_and(|r| r.bool())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    #[test]
    fn argument_block_matches_the_handlers_copy() {
        assert!(size_of::<MeleeArgs>() >= 68);
        assert_eq!(offset_of!(MeleeArgs, target), 16);
        assert_eq!(offset_of!(MeleeArgs, flags_a), 32);
        assert_eq!(offset_of!(MeleeArgs, flags_c), 34);
        assert_eq!(offset_of!(MeleeArgs, action), 36);
        assert_eq!(offset_of!(MeleeArgs, combat_flags), 40);
        assert_eq!(offset_of!(MeleeArgs, blend_in), 44);
        assert_eq!(offset_of!(MeleeArgs, time_in_melee), 48);
        assert_eq!(offset_of!(MeleeArgs, fallback), 60);
        assert_eq!(offset_of!(MeleeArgs, flags), 64);
    }
}
