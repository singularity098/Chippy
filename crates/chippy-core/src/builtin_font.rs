//! The built-in SoundFont: GeneralUser GS (v2.0.3) by S. Christian
//! Collins, a General MIDI and Roland GS SoundFont made for playing MIDI
//! files and game music, so MIDI sounds good before any SoundFont is
//! chosen. Its licence (`assets/soundfont/GeneralUser-GS-LICENSE.txt`) lets
//! software bundle it.
//!
//! It is part of the program (about 32 MB), read by the synthesizer the
//! first time MIDI plays.

/// The name it is listed under, among the SoundFonts found.
pub const NAME: &str = "Built-in";

/// The SF2 file's bytes.
pub fn sf2() -> &'static [u8] {
    include_bytes!("../../../assets/soundfont/GeneralUser-GS.sf2")
}

#[cfg(test)]
mod tests {
    #[test]
    fn loads_with_every_gm_program() {
        let font = rustysynth::SoundFont::new(&mut super::sf2()).unwrap();
        for program in 0..128 {
            assert!(
                font.get_presets()
                    .iter()
                    .any(|p| p.get_bank_number() == 0 && p.get_patch_number() == program),
                "no program {program}"
            );
        }
        // The drum kit.
        assert!(font
            .get_presets()
            .iter()
            .any(|p| p.get_bank_number() == 128));
    }
}
