// A C API over libsidplayfp for Chippy: load a tune from memory, pick a
// song, render stereo 16-bit samples with reSIDfp.
#include <cstring>
#include <cstdint>
#include <mutex>
#include <new>

#include "sidplayfp/sidplayfp.h"
#include "sidplayfp/SidTune.h"
#include "sidplayfp/SidTuneInfo.h"
#include "sidplayfp/SidConfig.h"
#include "sidplayfp/SidInfo.h"
#include "builders/residfp-builder/residfp.h"
#include "sidemu.h"

// The registers a chip was last sent, which csid_regs reads, are only cleared
// by a reset libsidplayfp never does: a new chip would start with whatever
// was in its memory, and one started again with the song before.
struct Builder : ReSIDfpBuilder {
    using ReSIDfpBuilder::ReSIDfpBuilder;
    void clear() {
        for (libsidplayfp::sidemu *chip : sidobjs)
            static_cast<libsidplayfp::c64sid *>(chip)->reset();
    }
};

struct csid {
    sidplayfp player;
    Builder builder;
    SidTune tune;
    csid(const uint8_t *data, uint32_t len)
        : builder("chippy"), tune(data, len) {}
};

static void copy_err(char *err, size_t n, const char *msg) {
    if (err && n) {
        strncpy(err, msg ? msg : "unknown error", n - 1);
        err[n - 1] = 0;
    }
}

extern "C" {

csid *csid_open(const uint8_t *data, uint32_t len, char *err, size_t errlen) {
    // A PSID/RSID header whose data starts past the end of the file, or
    // with less than 4 bytes of it: libsidplayfp reads the load address
    // (2 bytes) and the 2 after it from there unchecked.
    if (len >= 8 && (!memcmp(data, "PSID", 4) || !memcmp(data, "RSID", 4))) {
        uint32_t offset = (uint32_t(data[6]) << 8) | data[7];
        if (offset + 4 > len) {
            copy_err(err, errlen, "SID file ends before its music does");
            return nullptr;
        }
    }
    csid *s = new (std::nothrow) csid(data, len);
    if (!s) {
        copy_err(err, errlen, "out of memory");
        return nullptr;
    }
    if (!s->tune.getStatus()) {
        copy_err(err, errlen, s->tune.statusString());
        delete s;
        return nullptr;
    }
    return s;
}

void csid_close(csid *s) { delete s; }

unsigned csid_songs(csid *s) { return s->tune.getInfo()->songs(); }
unsigned csid_start_song(csid *s) { return s->tune.getInfo()->startSong(); }

// 0 title, 1 author, 2 released.
const char *csid_info(csid *s, unsigned i) {
    const SidTuneInfo *info = s->tune.getInfo();
    return i < info->numberOfInfoStrings() ? info->infoString(i) : "";
}

// 0 unknown, 1 6581, 2 8580, 3 any.
int csid_sid_model(csid *s) { return (int)s->tune.getInfo()->sidModel(0); }
// 0 unknown, 1 PAL, 2 NTSC, 3 any.
int csid_clock(csid *s) { return (int)s->tune.getInfo()->clockSpeed(); }
unsigned csid_sid_chips(csid *s) { return s->tune.getInfo()->sidChips(); }

// The MD5 used by the HVSC song length database (33 bytes with the NUL).
void csid_md5(csid *s, char *out) { s->tune.createMD5New(out); }

// The C64's KERNAL, BASIC and character ROMs (each may be NULL: the
// built-in stand-ins are used). Copied; call before csid_start.
void csid_set_roms(csid *s, const uint8_t *kernal, const uint8_t *basic, const uint8_t *chargen) {
    s->player.setRoms(kernal, basic, chargen);
}

// Starts song `song` (1-based) at `rate` Hz; returns 0 on success.
int csid_start(csid *s, unsigned song, uint32_t rate, char *err, size_t errlen) {
    // reSIDfp makes the tables all its chips share with the first of them,
    // unguarded: two threads at it at once, and one is left with tables the
    // other has freed.
    static std::mutex one_at_a_time;
    std::lock_guard<std::mutex> lock(one_at_a_time);
    s->tune.selectSong(song);
    if (!s->builder.getStatus()) {
        copy_err(err, errlen, s->builder.error());
        return -1;
    }
    s->builder.create(s->player.info().maxsids());
    if (!s->builder.getStatus()) {
        copy_err(err, errlen, s->builder.error());
        return -1;
    }
    s->builder.clear();
    s->builder.filter(true);
    SidConfig cfg;
    cfg.frequency = rate;
    cfg.playback = SidConfig::STEREO;
    cfg.samplingMethod = SidConfig::RESAMPLE_INTERPOLATE;
    cfg.fastSampling = false;
    cfg.sidEmulation = &s->builder;
    cfg.defaultSidModel = SidConfig::MOS6581;
    cfg.defaultC64Model = SidConfig::PAL;
    if (!s->player.config(cfg)) {
        copy_err(err, errlen, s->player.error());
        return -1;
    }
    if (!s->player.load(&s->tune)) {
        copy_err(err, errlen, s->player.error());
        return -1;
    }
    return 0;
}

// The registers last written to SID chip `sid` (0-based): 32 bytes.
// Returns 0 if there is no such chip.
int csid_regs(csid *s, unsigned sid, uint8_t *out) {
    return s->player.getSidStatus(sid, out) ? 1 : 0;
}

// Fills `buf` with `frames` stereo frames; returns the frames made.
// Silences voice `voice` (0-2) of SID chip `sid` (mute 1), or lets it play
// (0). Call after csid_start, which lets every voice play again.
void csid_mute(csid *s, unsigned sid, unsigned voice, int mute) {
    // (`enable` mutes, whatever sidplayfp.h says: reSIDfp's voice() takes
    // it as "mute". The voice goes quiet at its next control register
    // write, which tunes make on every note.)
    s->player.mute(sid, voice, mute != 0);
}

uint32_t csid_play(csid *s, int16_t *buf, uint32_t frames) {
    return s->player.play(buf, frames * 2) / 2;
}

}
