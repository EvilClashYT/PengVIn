<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/splash.svg">
    <img src="assets/logo-light.svg" alt="PengVIn" width="460">
  </picture>
</p>

<h1 align="center">PengVIn</h1>

<p align="center">
  The penguin supremacy
</p>

## Note

Windows is not and will not be supported.

## Requirements

- Linux with an AVX2-capable CPU.
- AMD, RDNA 2, 3 or 4. Currently mostly optimized for RDNA4.
- NVIDIA, GTX 16, RTX 20, RTX 30, RTX 40 or RTX 50.
- Intel Arc, experimental. Only tested on an Arc B570 so far.

## Install

[Download for Linux](https://pengvin.radicle.garden/raw/rad:z2K8fticzSEZb5PF9YDFk2GHY3V3b/46395a1f83c3a43c6086860c89e7459e06719786/PengVIn.AppImage)

In the file’s properties, allow `PengVIn.AppImage` to run as a program.

**Magnet link**

```text
magnet:?xt=urn:btih:452a6db9eb6e3d14f16aad785187564c57ed42b2&dn=PengVIn.AppImage
```

From a local checkout, run `./install.sh` instead.

## DLSSNR-AMD

PengVIn can run DLSSNR-AMD neural rendering on an AMD RDNA 4 GPU with RADV. Nightly also supports RDNA 3 desktop cards. It processes each real scene after upscaling and before frame generation, leaving the title's separate UI and PengVIn overlays untouched. Both SDR and HDR10 work. For HDR10, PengVIn applies the model's changes to the original 10-bit scene in linear light. The first activation builds the network in the background.

In **Graphics Components → Neural rendering**, click **Install**. It downloads NVIDIA's `nvngx_dlssnr.dll` 310.9.16 from [RankFTW/rhi-repo](https://github.com/RankFTW/rhi-repo/releases/tag/dlssnr-310.9.16-nvidia) and checks it against a known SHA-256. **Choose file…** uses your own copy instead (310.9.16 or 310.8.0), or a ZIP containing it. Enable and tune DLSSNR-AMD under **Graphics → Neural rendering**. Setup builds the native Vulkan adapter, verifies the release files, and extracts the model weights without loading the DLL. It needs a C++ compiler, Vulkan headers and loader development files, and Python 3; for an RDNA 3 card also `patch` and glslang 15 or newer.

```sh
pengvin setup dlssnr
pengvin run --set display.neural_rendering=true
```

You can choose `CC_SMALL_FP8`, `CC_SILVER_AARDWOLD`, or the optimized version of either for the next launch. Setup makes the optimized models from the ones in your DLL. **Model quality** sets how much of an optimized model runs in its faster form. PengVIn selects an available model automatically if the chosen one is not installed. See the [DLSSNR-AMD release](https://gitlab.com/mochizuki0323/DLSSNR-AMD/-/releases/v0.1.1-alpha-hotfix) for model and driver details.

## Credits

- 2SHY
- AnitaNothahit
- Arisechikun
- BigMac
- Boobaloo
- Cadyx
- cbd
- cerealfordinner
- Class
- ClosetPie
- Communist Austin Ayers
- d@wgson
- Dazd
- deadkid14
- Dot
- eryk (larp)
- Evil-Emps
- Exo
- FLOPPY
- Florens
- Freaknd
- freaky
- Fufunatorious
- goldfishdev
- Hellbound
- HeroOfOlympus
- Hufflez
- igotinfected
- Its-J
- Kasper
- Keldix
- Kix
- Kroete
- ligmaballs
- lobomfz
- LOCKhart
- luke was here :)
- Noranumi
- owlw
- P@bc
- packofmilk
- PassiverMenis
- post
- Raptorbk45
- Rollins
- sandhu-s
- Semog
- SenNerd
- Smimo
- songbrd
- tav5c
- TheAndyyManCan
- tupacfan04
- umceko
- v.v
- Valak
- VC12
- volcie
- Yasir
- Zaphod B.
- zocram
- ZOLDYCK1997
- zzd
- 私

## Extra credits

my beautiful wife
