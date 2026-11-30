// Chippy's C interface to ymfm: one chip of a given type, written to as
// the chip's bus would be, rendering stereo at the chip's own rate.
#include <cstdint>
#include <cstring>
#include <vector>

#include "ymfm_misc.h"
#include "ymfm_opl.h"
#include "ymfm_opm.h"
#include "ymfm_opn.h"

// Keep in step with ymfm-sys/src/lib.rs.
enum chippy_ymfm_type {
	T_YM2149 = 1,
	T_YM2203 = 2,
	T_YM2612 = 3,
	T_YM2608 = 4,
	T_YM2151 = 5,
	T_YM2413 = 6,
	T_YM3526 = 7,
	T_YM3812 = 8,
	T_YMF262 = 9,
	T_YM2610 = 10,
	T_YM2610B = 11,
	T_Y8950 = 12,
};

struct chippy_ymfm {
	virtual ~chippy_ymfm() {}
	virtual uint32_t rate() const = 0;
	virtual void write(uint32_t port, uint8_t reg, uint8_t data) = 0;
	virtual void generate(int32_t *stereo, uint32_t frames) = 0;
	virtual void reset() = 0;
	std::vector<uint8_t> mem[ymfm::ACCESS_CLASSES];
};

// The OPN family renders at clock/48 (about 166 kHz for a PC-98's OPNA),
// enough for the SSG and far cheaper than the default clock/8.
template <typename C> void tune(C &) {}
void tune(ymfm::ym2203 &c) { c.set_fidelity(ymfm::OPN_FIDELITY_MIN); }
void tune(ymfm::ym2608 &c) { c.set_fidelity(ymfm::OPN_FIDELITY_MIN); }
void tune(ymfm::ym2610 &c) { c.set_fidelity(ymfm::OPN_FIDELITY_MIN); }
void tune(ymfm::ym2610b &c) { c.set_fidelity(ymfm::OPN_FIDELITY_MIN); }

template <typename Chip>
struct chip_impl : chippy_ymfm, ymfm::ymfm_interface {
	chip_impl(int type, uint32_t clock) : m_chip(*this), m_type(type), m_clock(clock) {
		tune(m_chip);
		m_chip.reset();
	}
	uint32_t rate() const override { return m_chip.sample_rate(m_clock); }
	void reset() override { m_chip.reset(); }
	void write(uint32_t port, uint8_t reg, uint8_t data) override {
		uint32_t a = 2 * (port & 3);
		m_chip.write(a, reg);
		// The YM2149 latches its data on offset 2 (BC2 high).
		m_chip.write(m_type == T_YM2149 ? a + 2 : a + 1, data);
	}
	void generate(int32_t *out, uint32_t frames) override {
		typename Chip::output_data o;
		constexpr uint32_t N = Chip::OUTPUTS;
		for (uint32_t i = 0; i < frames; i++) {
			m_chip.generate(&o);
			int32_t l, r;
			switch (m_type) {
			case T_YM2608: case T_YM2610: case T_YM2610B:
				// FM left, FM right, SSG.
				l = o.data[0] + o.data[2 % N];
				r = o.data[1 % N] + o.data[2 % N];
				break;
			case T_YMF262:
				// Outputs A and C left, B and D right.
				l = o.data[0] + o.data[2 % N];
				r = o.data[1 % N] + o.data[3 % N];
				break;
			case T_YM2612: case T_YM2151:
				l = o.data[0];
				r = o.data[1 % N];
				break;
			default: {
				// Mono chips, and those whose outputs are separate voices
				// (the SSG's three channels, the OPLL's melody and rhythm).
				int32_t s = 0;
				for (uint32_t k = 0; k < N; k++)
					s += o.data[k];
				l = r = s;
			}
			}
			*out++ = l;
			*out++ = r;
		}
	}
	uint8_t ymfm_external_read(ymfm::access_class type, uint32_t address) override {
		auto &m = mem[type];
		return address < m.size() ? m[address] : 0;
	}
	void ymfm_external_write(ymfm::access_class type, uint32_t address, uint8_t data) override {
		auto &m = mem[type];
		if (address >= m.size()) {
			if (address >= (16u << 20))
				return;
			m.resize(address + 1);
		}
		m[address] = data;
	}
	Chip m_chip;
	int m_type;
	uint32_t m_clock;
};

extern "C" {

chippy_ymfm *chippy_ymfm_new(int type, uint32_t clock) {
	switch (type) {
	case T_YM2149: return new chip_impl<ymfm::ym2149>(type, clock);
	case T_YM2203: return new chip_impl<ymfm::ym2203>(type, clock);
	case T_YM2612: return new chip_impl<ymfm::ym2612>(type, clock);
	case T_YM2608: return new chip_impl<ymfm::ym2608>(type, clock);
	case T_YM2151: return new chip_impl<ymfm::ym2151>(type, clock);
	case T_YM2413: return new chip_impl<ymfm::ym2413>(type, clock);
	case T_YM3526: return new chip_impl<ymfm::ym3526>(type, clock);
	case T_YM3812: return new chip_impl<ymfm::ym3812>(type, clock);
	case T_YMF262: return new chip_impl<ymfm::ymf262>(type, clock);
	case T_YM2610: return new chip_impl<ymfm::ym2610>(type, clock);
	case T_YM2610B: return new chip_impl<ymfm::ym2610b>(type, clock);
	case T_Y8950: return new chip_impl<ymfm::y8950>(type, clock);
	default: return nullptr;
	}
}

void chippy_ymfm_free(chippy_ymfm *c) { delete c; }
uint32_t chippy_ymfm_rate(chippy_ymfm *c) { return c->rate(); }
void chippy_ymfm_reset(chippy_ymfm *c) {
	c->reset();
}
void chippy_ymfm_write(chippy_ymfm *c, uint32_t port, uint8_t reg, uint8_t data) {
	c->write(port, reg, data);
}
void chippy_ymfm_generate(chippy_ymfm *c, int32_t *stereo, uint32_t frames) {
	c->generate(stereo, frames);
}

// Fills the chip's memory of class `access` (1: ADPCM-A, 2: ADPCM-B,
// 3: PCM) from `offset`: a ROM, or a VGM's data block.
void chippy_ymfm_set_memory(chippy_ymfm *c, int access, uint32_t offset, const uint8_t *data,
                            size_t len) {
	if (access <= 0 || access >= ymfm::ACCESS_CLASSES)
		return;
	auto &m = c->mem[access];
	if (m.size() < offset + len)
		m.resize(offset + len);
	memcpy(&m[offset], data, len);
}

// Empties the memory the chip writes itself (the YM2608's ADPCM RAM).
void chippy_ymfm_clear_memory(chippy_ymfm *c, int access) {
	if (access > 0 && access < ymfm::ACCESS_CLASSES)
		c->mem[access].clear();
}
}
