// Chippy's way into AdPlug: a song opened from memory (its companion files,
// such as a ROL's instrument bank, asked of Rust by name), played through
// Nuked OPL3, and a silent second player to measure how long it runs and
// whether it loops.

#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

#include <binstr.h>

#include "adplug.h"
#include "nemuopl.h"

extern "C" {
// Asks for the file `name`; the answer is given with
// chippy_adplug_sink_put(sink, ...). Returns 0 if there is no such file.
typedef int (*chippy_adplug_read_fn)(void *user, const char *name, void *sink);
}

namespace {

// A file's bytes, read through libbinio.
class MemStream : public binisstream {
public:
  explicit MemStream(std::unique_ptr<std::vector<unsigned char>> d)
      : binsbase(d->data(), d->size()), binisstream(d->data(), d->size()),
        buf(std::move(d)) {
    // As AdPlug's own provider opens files.
    setFlag(binio::BigEndian, false);
    setFlag(binio::FloatIEEE);
  }

private:
  std::unique_ptr<std::vector<unsigned char>> buf;
};

class Provider : public CFileProvider {
public:
  Provider(chippy_adplug_read_fn read, void *user) : read(read), user(user) {}

  binistream *open(std::string name) const override {
    auto buf = std::make_unique<std::vector<unsigned char>>();
    if (!read || !read(user, name.c_str(), buf.get()))
      return nullptr;
    return new MemStream(std::move(buf));
  }

  void close(binistream *f) const override {
    delete static_cast<MemStream *>(f);
  }

private:
  chippy_adplug_read_fn read;
  void *user;
};

// A chip that only counts the notes started on it.
class CountOpl : public Copl {
public:
  CountOpl() { currType = TYPE_OPL3; }
  void write(int reg, int val) override {
    if ((reg >= 0xb0 && reg <= 0xb8 && (val & 0x20)) ||
        (reg == 0xbd && (val & 0x20) && (val & 0x1f)))
      keyons++;
  }
  void init() override {}
  unsigned long keyons = 0;
};

float refresh_of(CPlayer *p) {
  float r = p->getrefresh();
  return r > 0.1f && r < 100000.0f ? r : 70.0f;
}

} // namespace

struct chippy_adplug {
  chippy_adplug(const char *path, unsigned rate, chippy_adplug_read_fn read,
                void *user)
      : path(path), provider(read, user), opl(rate) {}
  ~chippy_adplug() {
    delete player;
    delete prober;
  }
  std::string path;
  Provider provider;
  CNemuopl opl;
  CPlayer *player = nullptr;
  CountOpl count;
  CPlayer *prober = nullptr;
  unsigned default_subsong = 0;
};

extern "C" {

void chippy_adplug_sink_put(void *sink, const unsigned char *data, size_t len) {
  auto *v = static_cast<std::vector<unsigned char> *>(sink);
  v->assign(data, data + len);
}

// Opens the song at `path` (a name for the players to go by, and for
// `read` to find it and its companions), playing at `rate` Hz. NULL if no
// player takes it.
chippy_adplug *chippy_adplug_open(const char *path, unsigned rate,
                                  chippy_adplug_read_fn read, void *user) {
  try {
    auto a = std::make_unique<chippy_adplug>(path, rate, read, user);
    a->player =
        CAdPlug::factory(a->path, &a->opl, CAdPlug::players, a->provider);
    if (!a->player)
      return nullptr;
    a->default_subsong = a->player->getsubsong();
    return a.release();
  } catch (...) {
    return nullptr;
  }
}

void chippy_adplug_close(chippy_adplug *a) { delete a; }

// The subsong the player starts on by itself (Westwood's ADL: 2).
unsigned chippy_adplug_default_subsong(chippy_adplug *a) {
  return a->default_subsong;
}

unsigned chippy_adplug_subsongs(chippy_adplug *a) {
  unsigned n = a->player->getsubsongs();
  return n ? n : 1;
}

void chippy_adplug_rewind(chippy_adplug *a, int subsong) {
  try {
    a->player->rewind(subsong);
  } catch (...) {
  }
}

// Runs the player for one tick; 0 once the song has ended (it may go on
// playing, from its loop).
int chippy_adplug_update(chippy_adplug *a) {
  try {
    return a->player->update() ? 1 : 0;
  } catch (...) {
    return 0;
  }
}

// Ticks a second, now.
float chippy_adplug_refresh(chippy_adplug *a) { return refresh_of(a->player); }

// Renders `frames` stereo frames of the chip.
void chippy_adplug_render(chippy_adplug *a, short *out, int frames) {
  a->opl.update(out, frames);
}

// The song's type (0), title (1), author (2) or description (3), copied
// into `buf`; returns its full length.
int chippy_adplug_text(chippy_adplug *a, int what, char *buf, int len) {
  std::string s;
  try {
    switch (what) {
    case 0: s = a->player->gettype(); break;
    case 1: s = a->player->gettitle(); break;
    case 2: s = a->player->getauthor(); break;
    default: s = a->player->getdesc(); break;
    }
  } catch (...) {
  }
  if (len > 0) {
    size_t n = s.size() < (size_t)len - 1 ? s.size() : (size_t)len - 1;
    memcpy(buf, s.data(), n);
    buf[n] = 0;
  }
  return (int)s.size();
}

// Plays subsong `subsong` silently on a second player: how long (ms) until
// it says the song has ended (0 if not within `max_ms`); in `loops`
// whether it starts notes in the `after_ms` after that (it plays on from a
// loop rather than stopping), and in `notes` whether it starts any before.
unsigned long chippy_adplug_probe(chippy_adplug *a, int subsong,
                                  unsigned long max_ms, unsigned long after_ms,
                                  int *loops, int *notes) {
  *loops = 0;
  *notes = 0;
  try {
    if (!a->prober)
      a->prober =
          CAdPlug::factory(a->path, &a->count, CAdPlug::players, a->provider);
    CPlayer *p = a->prober;
    if (!p)
      return 0;
    p->rewind(subsong);
    a->count.keyons = 0;
    double ms = 0;
    bool ended = false;
    while (ms < max_ms) {
      if (!p->update()) {
        ended = true;
        break;
      }
      ms += 1000.0 / refresh_of(p);
    }
    *notes = a->count.keyons > 0;
    if (!ended) {
      *loops = 1;
      return 0;
    }
    a->count.keyons = 0;
    for (double t = 0; t < after_ms; t += 1000.0 / refresh_of(p))
      p->update();
    *loops = a->count.keyons > 0;
    return (unsigned long)ms;
  } catch (...) {
    return 0;
  }
}

} // extern "C"
