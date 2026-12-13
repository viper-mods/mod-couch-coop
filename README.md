# Couch Co-op

San Andreas-style shared-screen 2-player local co-op for GTA VI! Player 2 controls Jason/Lucia using a 2nd controller of any kind: Xbox, PlayStation/DualSense or one of each (or Keyboard IJKL fallback) with full movement, sprinting, aiming/shooting with an on-screen aim reticle and target lock, real melee strikes, a shared wanted level (cops chase and fight Player 2 too), weapon cycling, vehicle sharing + drive-bys, dynamic San Andreas shared camera framing, Auto-Revive/Invincible modes, friendly-fire toggle, and drop-in/drop-out via Alt+C or Controller #2 Start.

A [VIper](https://github.com/viper-community/viper) mod for GTA VI. Install it from the mod store
in the VIper launcher.

## Building

```sh
rustup target add x86_64-pc-windows-msvc
cargo build --release --locked
```

The DLL is `target/x86_64-pc-windows-msvc/release/viper_couch_coop.dll`.

## Releasing

Bump `version` in `Cargo.toml`, add a `## v<version>` section to `CHANGELOG.md`, and merge the
change into `main` through a pull request. GitHub Actions builds and attests the DLL, and the
VIper marketplace publishes it after its checks. See
[docs/mod-repos.md](https://github.com/viper-community/viper/blob/main/docs/mod-repos.md).

Don't edit `.github/` or `CODEOWNERS`: they come from the VIper template.

## License

GPL-3.0-or-later. See `LICENSE`.

## Credits

- **hwayneq** (`@hwayneq`, [Discord](https://discord.com/users/1204043997656645633)) — original Couch Co-op request
- **Sore But Whole** (`@sore_but_whole`, [Discord](https://discord.com/users/440303294829821953)) — mixed controller testing
- **cruzz** (`@cruxzzzz`, [Discord](https://discord.com/users/1376090414469091349)) — co-op feedback & testing
- **Anna (𝕯𝖗𝖆𝖞𝖙𝖍𝖎)** (`@draythianna.com`, [Discord](https://discord.com/users/1076323113899409500), [GitHub](https://github.com/Draythianna)) — controller + K&M testing
