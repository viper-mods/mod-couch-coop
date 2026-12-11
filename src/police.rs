//! The police and Player 2.
//!
//! Player 2's ped is in the player's relationship group, so on its own the game never makes her
//! wanted: her crimes are an NPC's, and cops leave her alone. Couch Co-op shares the wanted level
//! instead (as two players of one crew): Player 2's crimes raise Player 1's wanted level, and while
//! the team is wanted, cops near Player 2 (and any cop she attacked) fight her.

use alloc::collections::BTreeSet;

/// Law enforcement ped models (police, park rangers, coast guard, SWAT, navy).
pub const LAW_MODELS: &[u64] = &[
    0x38F7_2C47_5916_5F35, // s_m_m_dirtycops_00
    0xA818_DEF9_0575_E389, // s_m_m_dirtycops_01
    0x1790_F600_F07B_321B, // s_f_m_dirtycops_00
    0xE309_3586_4A8F_DB5A, // s_m_x_aa_armoredswat_00
    0x7836_2824_84C6_4B0B, // s_m_x_aa_coastguardtacticallight_00
    0xEE73_56B2_4682_FB94, // s_m_x_aa_elitecoastguard_00
    0xD69B_1466_8E2B_5676, // s_m_x_aa_coastguardboat_00
    0x7C16_0984_8CA4_9D85, // s_m_x_aa_coastguard_00
    0x12CD_96FF_8452_592A, // s_f_x_aa_coastguard_00
    0x3FDC_A8BF_D9F8_00AE, // s_m_x_aa_navycombat_00
    0xA562_4D7F_943B_F2D0, // s_m_x_aa_parkranger_00
    0x9B6F_2398_3ACB_EF8A, // s_f_x_aa_parkranger_00
];

/// Words in a vehicle's shown name that mark a police vehicle.
const POLICE_WORDS: &[&str] = &[
    "police", "sheriff", "ranger", "trooper", "patrol", "interceptor", "swat", "unmarked", "vcpd", "lcpd",
];

/// Whether a vehicle name is a police vehicle's.
pub fn is_police_vehicle_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    POLICE_WORDS.iter().any(|w| n.contains(w))
}

/// A crime Player 2 committed, as Couch Co-op counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Crime {
    /// Fired a gun with a cop close enough to see it.
    ShotsNearCops,
    /// Shot at, hit or attacked a cop.
    AttackedCop,
}

impl Crime {
    /// The wanted level the crime gives at least.
    pub fn level(self) -> u32 {
        match self {
            Crime::ShotsNearCops => 1,
            Crime::AttackedCop => 2,
        }
    }
}

/// The wanted level to set for `crime`, or `None` to leave it: never lower, never above the
/// game's current maximum (0 while "never wanted" is on), never while the police ignore the player.
pub fn raised_level(current: u32, max: u32, ignored: bool, crime: Crime) -> Option<u32> {
    let want = crime.level().min(max);
    (!ignored && want > current).then_some(want)
}

/// How far a cop sees Player 2 fire.
pub const WITNESS_RADIUS_M: f32 = 60.0;
/// Cops this close to Player 2 (and closer to her than to Player 1) are sent after her.
pub const ENGAGE_RADIUS_M: f32 = 45.0;
/// Most cops sent after Player 2 per check.
pub const ENGAGE_MAX: usize = 4;
pub const ENGAGE_EVERY_MS: u64 = 1_500;

/// Police vehicle models, filled once from the game's catalogue.
#[derive(Default)]
pub struct PoliceModels {
    pub vehicles: BTreeSet<u64>,
    pub filled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wanted_level_is_only_ever_raised_within_the_maximum() {
        assert_eq!(raised_level(0, 5, false, Crime::ShotsNearCops), Some(1));
        assert_eq!(raised_level(0, 5, false, Crime::AttackedCop), Some(2));
        assert_eq!(raised_level(3, 5, false, Crime::AttackedCop), None, "never lowered");
        assert_eq!(raised_level(1, 5, false, Crime::ShotsNearCops), None);
        assert_eq!(raised_level(0, 0, false, Crime::AttackedCop), None, "never wanted is on");
        assert_eq!(raised_level(0, 1, false, Crime::AttackedCop), Some(1), "capped at the maximum");
        assert_eq!(raised_level(0, 5, true, Crime::AttackedCop), None, "ignored by the police");
    }

    #[test]
    fn police_vehicle_names() {
        assert!(is_police_vehicle_name("Vapid Police Cruiser"));
        assert!(is_police_vehicle_name("Park Ranger"));
        assert!(!is_police_vehicle_name("Pegassi Infernus"));
    }
}
