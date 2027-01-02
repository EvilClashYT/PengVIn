#pragma once

#include <KScreen/Mode>
#include <KScreen/Output>
#include <libdrm/drm_mode.h>

namespace Hdmi {
using Policy = KScreen::Output::VrrPolicy;
using Cap = KScreen::Output::Capability;

struct Profile {
    bool hdr;
    Policy vrr;
    bool wcg = hdr;
};

inline bool matches(const KScreen::Output &out, Profile profile)
{
    return out.isHdrEnabled() == profile.hdr && out.isWcgEnabled() == profile.wcg &&
           (!out.capabilities().testFlag(Cap::Vrr) || out.vrrPolicy() == profile.vrr);
}

inline bool supportsLink(const KScreen::Mode &mode, bool frl, bool hdr, bool dsc)
{
    const bool cta118 = mode.size() == QSize(3840, 2160) && qAbs(mode.refreshRate() - 120) <= 0.01;
    const auto t = mode.cvt();
    if (!t)
        return cta118;
    constexpr auto unsupported = DRM_MODE_FLAG_3D_MASK | DRM_MODE_FLAG_INTERLACE | DRM_MODE_FLAG_DBLSCAN |
                                 DRM_MODE_FLAG_DBLCLK | DRM_MODE_FLAG_CLKDIV2;
    if ((t->flags & unsupported) || !t->hdisplay || !t->vdisplay ||
        mode.size() != QSize(t->hdisplay, t->vdisplay) || t->htotal <= t->hdisplay ||
        t->vtotal <= t->vdisplay || t->vscan > 1 ||
        t->clock <= (hdr ? 594000 * 8 / 10 : 594000) || t->clock > INT32_MAX / 1000)
        return false;
    const double hz = 1000.0 * t->clock / t->htotal / t->vtotal;
    if (!(qAbs(mode.refreshRate() - hz) <= 0.01))
        return false;
    if (cta118 && t->clock == 1188000 && t->htotal == 4400 && t->vtotal == 2250)
        return true;
    // Let KMS validate active UHD modes in the nouveau_frl_probe_dsc range.
    if (frl && dsc && mode.size() == QSize(3840, 2160) && qRound(hz) > 120 && qRound(hz) <= 160)
        return true;
    // Only KMS sees the actual lane limits and audio budget in nouveau_frl_probe.
    // Reject timings that cannot fit even on four 12 Gbit/s lanes with 16b/18b coding.
    return frl && quint64(t->clock) * t->hdisplay * 30 * 18 <= 48000000ULL * 16 * t->htotal;
}

inline bool supported(const KScreen::Output &out, Profile profile, bool frl = false, bool dsc = false)
{
    const auto mode = out.currentMode();
    const auto caps = out.capabilities();
    if (profile.hdr || profile.vrr != Policy::Never) {
        if (!mode || !supportsLink(*mode, frl, profile.hdr, dsc))
            return false;
    }
    return (!profile.hdr || (caps.testFlag(Cap::HighDynamicRange) && caps.testFlag(Cap::WideColorGamut))) &&
           (profile.vrr == Policy::Never || caps.testFlag(Cap::Vrr));
}

inline constexpr Profile fixedSdr{false, Policy::Never};
inline constexpr Profile choices[] = {
    {true, Policy::Automatic}, {true, Policy::Never}, {false, Policy::Automatic}, fixedSdr
};
}
