# CLAUDE.md

Notes for Claude working on Chippy. See `README.md` for what the project is.

## Git workflow

- **Commit and push directly to `main`.** Don't create feature branches or open pull requests
  unless the owner asks for one.
- Claude Code setups (the web version especially) may create their own working branch for the
  session. Even then, don't use that branch: commit on `main` and push `main`
  (`git push origin HEAD:main`). Don't push the session branch.
- This is a solo project: branches and PRs add very little here and create unwanted overhead.

## Android and desktop parity

- The desktop app (`crates/chippy`, Slint) and the Android app (`android/`, Compose over
  `crates/chippy-android`) keep feature parity unless the owner asks otherwise. When you add or
  change a feature in one, do the same in the other in the same piece of work, without being
  asked, adapted to that platform's way of working (touch instead of mouse, a menu button
  instead of a right-click, and so on). A request that names one platform ("on Android, ...")
  still means both, unless it says the other shouldn't change.
- Leave a feature out of one only where that platform can't have it or the owner said so, and
  record the exception below (and in the README) so it isn't taken for a gap later. If it's
  unclear whether something belongs on both, ask.
- When finishing, say which platforms the change covers.
- Known, intended differences: desktop-only window things (window size/place, zoom, fullscreen,
  single instance, native Wayland, MPRIS/media keys, playlist columns and their automatic widths, the update check,
  the bottom bar's controls that give way as it narrows, the volume last: Android has no volume control or zoom);
  Android-only system things (media session and notification, All files access, audio focus). Network
  (`smb://`) shares are desktop-only (the owner's decision, 2026-12-13: not worth an SMB
  client on Android).

## Keeping Chippy and Tabby in step

Chippy uses code from Tabby: the `tablature` crate (tab files, fingering, notation), fetched by Cargo from Tabby's `main`
on GitHub and pinned in `Cargo.lock`. (Tabby likewise uses code from
Chippy.) Whenever you change code in either repository, keep both up to date
without being asked:

- Before working here, update the pin to Tabby's latest `main`
  (`cargo update -p tablature`), build and test, and commit the `Cargo.lock` change with
  your work (or on its own, if it is all that changed).
- After pushing a change here that Tabby uses (anything in the crates it
  depends on), update Tabby's pin to this commit too, build and test it
  there, and push it. A change to the crates both use must keep the other
  app building: fix it in the same piece of work.
- If both repositories aren't in the session, add the other one (it is
  `singularity098/Tabby` on GitHub).

## Android signing

The APK is signed with the release key from the repository secrets (`ANDROID_KEYSTORE_BASE64`,
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`), decoded by the
workflow; never commit a keystore (owner, 2026-12-23: a key used to be committed).

## Versions, builds and updates

(owner, 2026-12-23) The version is in `Cargo.toml`, the build is the `release.yml` run number (never
rename the file: that restarts the count), the channel release, dev or local (`APP_BUILD` /
`APP_CHANNEL`). `release.yml` starts everything: it calls `ci.yml`, `android.yml` and `windows.yml`,
so all platforms share one number (it is Android's `versionCode` too), then publishes main to the
rolling `dev` pre-release and a `v<version>` tag as a release (`.github/scripts/publish-release.sh`).
`crates/chippy/src/update.rs` has the About line and the daily update check (desktop only, off by
default in local builds; `update.json` beside the settings): it only notifies and links, never
downloads or installs. **Android has no update check** (owner: no network permission); it shows the
version line only. Keep Actions artifact names (Yoink follows them). Never create a version tag or
release without asking.

(owner, 2026-12-25) Everything about the update check (on/off, Releases/Dev builds, Check Now
with its answer, Get it) is in the About dialog, not in the settings, in every one of the owner's
desktop apps. Check Now checks at once, whatever the daily limit and the on/off say.

## Lunar Magma, About and the licence

- Lunar Magma is the name the owner publishes this software under (owner, 2026-12-21). The About dialog shows its logo: on the desktop from the end of the settings (`about.slint`), on Android from Settings → About. Everything about the app (version, credits, paths, disclaimers) is in the dialog: Settings has only the button, no About section around it (owner, 2026-12-21).
- The logo is three white layers in `assets/lunar-magma/` (moon, lunar, magma) that `LunarMagmaLogo` colours with the theme's paint; the README uses `lunar-magma-{dark,light}.svg` beside them.
- On Android it's drawn as paths in the theme's colours (`ui/LunarMagma.kt`).
- Our own code is MIT (`LICENSE`), but the built app as a whole is under the GPL 3 (`licenses/GPL-3.0.txt`, which every package ships) because of some of the players built into it. Keep saying so in the README and the About dialog, and don't promise MIT for the binaries. The `*-sys` crates keep their libraries' own licences.
