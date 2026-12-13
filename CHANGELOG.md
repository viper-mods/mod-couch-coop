# Changelog

## v0.1.12

- **Fixed: Keyboard (WASD) bleeding into Player 2 in 1-controller + Keyboard & Mouse mode.**
  - On Vodka / LARP / VIctory / Darner, `Controller #1 (GameInput)` (`Make::Unknown`) is the
    runtime's virtual merged pad that also injects WASD keyboard-to-gamepad fallback whenever the
    controller stick is centered, causing Player 1's keyboard movement to steer Player 2 too.
  - In single-controller (`controllers <= 1`) setups, **`Auto`** now prefers **`XInput controller 1`**
    over **`Controller #1 (GameInput)`** whenever XInput is connected (upgrading immediately from
    any sticky `GameInput` selection), while keeping **`AllUser0`** P1 pad suppression active —
    giving 100% independent Player 1 (K&M) and Player 2 (controller) movement with zero keyboard
    bleed. Native DualSense (GameInput-only, no XInput) still falls back cleanly to `GameInput`,
    and 2-controller setups are unchanged.
  - Renamed `Make::Unknown` label from `(pad)` to `(GameInput)` so `Controller #1 (GameInput)` is
    clearly distinguished from `XInput controller 1` in the `P2 Input` menu.

## v0.1.11

- **Fixed: 1-controller + Keyboard & Mouse reliability (`Auto` + virtual/Moonlight controllers).**
  - Fixed a bug in `Auto` mode where `Mirror` marking the sole controller as Player 1's before
    blocking engaged caused `Auto` to drop the sticky pad for 600 ms every 250 ms re-scan.
  - When only 1 controller is connected (K&M + 1 Pad), **Block P2 Pad from P1** now neutralizes
    all User 0 GameInput readings inside `Pad_Update` (`AllUser0`) instead of matching only a
    single cached pointer — preventing virtual/Moonlight/Vodka GameInput wrapper or reconnect
    pointer mismatches while keeping `viper_kbm` working normally (2-controller setups still
    target only P2's exact device pointer so P1's controller stays untouched).
- **Improved: `P2 Input` menu cycling & live `Block P2 Pad from P1` status.**
  - `P2 Input` now skips disconnected slots and cycles only through `Auto`, currently connected
    controllers, and `Keyboard (IJKL)` (instead of 13 slots with empty ghost controllers).
  - Renamed `Auto` label to **`Auto (2nd pad, or only pad for K&M)`** so 1-pad K&M players know
    they don't need 2 controllers.
  - **Block P2 Pad from P1** now displays live status right on the menu row (e.g.
    `On (blocking Controller #1 (pad))`, `On (will block Controller #1 (pad))`,
    `On (P2 is Keyboard)`, `On (waiting for pad)`, or `Off`) and updates immediately when `P2 Input`
    is changed while Co-op is already running.

## v0.1.10

- **New: "Block P2 Pad from P1" toggle (Keyboard & Mouse + 1 Controller).** When Player 1 uses
  Keyboard & Mouse and Player 2 uses a single controller, GTA VI natively reads that same
  controller for Player 1 too, moving both Jason and Lucia at once. Turning on **Block P2 Pad
  from P1** in the Couch Co-op menu (persisted in `mods/viper_couch_coop.toml` and mod storage)
  stops Player 2's controller from driving Player 1 while keeping Keyboard & Mouse (`viper_kbm`)
  and Player 1's own controller (in 2-pad setups) working normally. Releases automatically when
  any mod menu opens, when Couch Co-op is turned off, or when P2 is on Keyboard (IJKL).

## v0.1.9

- **Fixed: double presses in mod menus.** With several mods installed, one tap of an arrow key,
  Enter, the D-pad or A / Cross could count twice (moving two rows, or selecting and then closing
  the menu). Built on VIper 08494111, which stops the controller copy that older mods needed from
  being read a second time; one updated mod with a menu fixes it for every mod menu.

## v0.1.8

- **New controller chord: View + D-pad down** (hold it, 600 ms) opens the mod menus, instead of L3 + R3, which also is the game's focus mode. Change it with `pad_menu_chord` under `[viper]` in this mod's settings (for example `"L3+R3"` for the old one), and `pad_menu_hold_ms` for the hold time. Every mod uses the same chord. Arrow keys and controller buttons count once in menus. New: `game_language` under `[viper]` runs the game in any of its 13 languages, Japanese included (VIper 3b3fe10f).

## v0.1.7

- **Mixed controllers work.** Player 2 can now use a PlayStation controller (DualSense, native or
  through DualSense Options) next to an Xbox controller, either way round. Before, Player 2 was
  only read from Xbox-style (XInput) controllers, so with one of each Jason spawned but never moved.
  "P2 Input" lists every controller the game sees; **Auto** takes the first one that isn't Player
  1's (preferring the one that's being used). If Auto can't tell them apart, Player 2 holds
  **View / Share** on their own controller for a second to take it. Two PlayStation controllers
  should work the same way. Tested on our test setup, not yet on every controller pair: tell us in
  the Discord thread how yours work.
- **Aim reticle.** While Player 2 aims (LT) or fires, a blue crosshair shows where their gun points
  and red brackets mark the target the aim locked on. With empty hands, amber brackets mark the
  person Player 2 would punch.
- **Aiming is reliable.** Player 2's gun is drawn again whenever their hands are empty (the gun
  often wasn't drawn after Player 2 joined, so LT did nothing), and RT fires straight away instead
  of waiting several seconds for the aim pose.
- **Real melee.** B puts Player 2 into the game's own melee against the person in front: proper
  punches and kicks. Press B again to keep fighting; move the stick to stop.
- **The police see Player 2.** Player 2's crimes count for the team: firing near cops gives a
  wanted level, attacking a cop gives two stars, and that cop fights back. While you're wanted,
  cops near Player 2 go after her. "Never wanted" and wanted-level cheats are respected.
- Same keys and settings as before (your P2 Input choice is kept). VIper ac1a9aae: mod menus open on an L3 + R3 hold, a tap stays the game's focus mode.

## v0.1.6

- **Controller menus work alongside every other mod**: **L3 + R3** opens the newest mod's "VIper Mods" picker even when older mods are installed, and while any mod menu is open the game gets no controller or menu-key input at all (B no longer punches, D-pad up no longer opens the phone) until you let go of the buttons. Native DualSense under every runtime, LARP included (VIper 707533a1).

## v0.1.5

- Menu works with a controller (hold L3+R3 to open; VIper framework aa18256e).

## v0.1.4

- **Player 2 can aim and shoot.** Hold LT to aim: Player 2 raises their gun and turns to the
  target (aim assist picks the nearest person in front). Hold RT to fire. Before, Player 2 never
  fired because the game wouldn't give the character a working gun task; VIper now has a proper
  way to do that (VIper 17163315).
- Player 2 stands still while aiming and walks again when you let go of LT/RT.
- Shooting from a car (drive-by) is unchanged.
- Same keys and settings as before.

## v0.1.3

- **Player 2 responds right away and keeps moving.** The mod now reads the second controller on
  every update VIper gets and keeps one walk order running while the stick points the same way.
  Before, the walk order was thrown away and given again 8 times a second, and Player 2 stood
  still for a moment after each one. Letting go of the stick now stops Player 2 where they are.
- **The game's AI no longer takes Player 2 over.** When the character starts doing something on its
  own (running off scared, joining a fight, the story partner following you), the mod takes it back
  at once.
- **Melee hits the person in front of you, then you're in control again.** B (or RT with no gun)
  goes for the nearest person in front of Player 2, never Player 1, for under 2 seconds, and moving
  the stick ends it early. Before, it started the game's full combat AI against whoever stood
  nearest, even behind Player 2, and never stopped it.
- **Player 2's controller stays Player 2's.** With "Auto" input, one missed read of controller 2
  no longer switches Player 2 to controller 1 for that moment.
- **Player 2 can drive their own car (new, untested).** In a car that isn't Player 1's, with
  Player 2 at the wheel: hold RT to drive (how far you press it sets the speed), steer with the left
  stick, let go of RT to stop.
- Auto-board waits until Player 2 lets go of the stick, so walking away from your car works.
- Known issue: Player 2's aiming and shooting are still unreliable. The game only fires for a
  character that already has a gun task, and the command that gives one didn't work in testing.
  A proper fix needs a VIper update.
- Same keys and settings as before.

## v0.1.2

- **Fix: no more crash when the menu opens.** The previous release was built on a VIper menu change (text that shrinks to fit) that made the game crash with a "device removed" error whenever this mod's menu opened. The menu is back to the VIper 0.2.24 one; your keys and settings are kept (VIper 8711262f).

## v0.1.1

- Built on VIper framework 9d713180: menu text that is too long now shrinks, then ends in "…".
- No change to what the mod does or to its keys.

## v0.1.0

- Repository created from the VIper monorepo (`mods/examples/couch-coop`). Same behaviour as the
  store's v0.1.0.
