# Off before Linux 7.4. Desktops need it for HDR and VRR, so nouveau_drm_device_init() leaves it out only if the driver offers neither on any monitor. With nouveau.edp=1, an eDP panel with VRR counts too.
s/^static int nouveau_atomic = 0;$/static int nouveau_atomic = -1;/
s/"Expose atomic ioctl (default: disabled)"/"Expose atomic ioctl (default: if a DisplayPort monitor can use HDR10 or VRR)"/
# The driver's operations are a struct before Linux 7.4 and a macro after, so the fdinfo hook goes in here.
s/^\(\t\.postclose = nouveau_drm_postclose,\)\( *\\\)\?$/&\n\t.show_fdinfo = nouveau_show_fdinfo,\2/
# Linux 7.3.11 and 7.4 already wait like this, 7.2 doesn't.
s/dma_fence_wait(done_fence, true)/dma_fence_wait(done_fence, false)/
# DisplayPort tells the firmware how much room a line has for sound. The divisor needs more than 32 bits, or most modes tell
# it nothing and sound can stay silent. Linux has that since 7.3.10 and 7.4 (55a36ac33a2c by Luděk Habarta).
s/ratioF = div_u64(ratioF, 8 \* (u64) minRate \* outp->dp\.link_nr);/ratioF = div64_u64(ratioF, 8 * minRate * outp->dp.link_nr);/
# The numbers have to fit the speed in use, which is below the highest one if that one failed.
/^nv50_sor_dp_watermark_sst(/,/^}/s/outp->dp\.link_\(nr\|bw\)/outp->dp.lt.\1/g
# With 1, the firmware also saves memory that has to be set up fresh after waking up. Linux sends that for every sleep since 7.3.
# After a deep sleep, an RTX 4090 stopped every program that was new on the card. Only a deep sleep gets the 0 of Linux 7.2.
s/^#include "nvrm\/fbsr\.h"$/&\n#include <linux\/suspend.h>/
s/^\tctrl->bEnteringGcoffState = 1;$/\tctrl->bEnteringGcoffState = pm_suspend_target_state != PM_SUSPEND_MEM;/
