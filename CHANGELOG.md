# Changelog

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
