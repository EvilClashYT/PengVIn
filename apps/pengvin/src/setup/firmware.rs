//! Nouveau firmware for the driver switch, including the newer version for GB206 and GB207.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

use pengvin_core::config::en;

use super::{sdk, tool};
use crate::run::Reporter;
use crate::run::failure::{At, Failure};
use crate::settings::Settings;

/// The firmware Nouveau asks for by itself.
pub const STANDARD: &str = "570.144";
pub const NEWER: &str = "580.196.11";
/// The files as Nouveau names them, with their SHA-256.
pub const FILES: [(&str, &str); 3] = [
    (GSP, "aea283fdff102805378392553a2a9824e0a2be0f0190f13b7bfbd990d0da279c"),
    (BOOTLOADER, "462a0e0941f151a199a954332c72ac631f9c68ea81ecdb2b1b3acef802b08c4d"),
    (FMC, "6c7b4f0f7a67904906a372c00b70f6dbbada8afbc208509b796972d2db6be48b"),
];
const GSP: &str = "gsp-580.196.11.bin";
const BOOTLOADER: &str = "bootloader-580.196.11.bin";
const FMC: &str = "fmc-580.196.11.bin";

const LINUX_FIRMWARE: &str = "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/20261124";
const LICENCE_SHA: &str = "bc5225a57f49c5249dcf238e4ae6437811677a2a8a7f579c3d839e058653ee44";

pub struct Blob {
    pub name: &'static str,
    source: &'static str,
    pub sha256: &'static str,
}

// linux-firmware 20261124 WHENCE links several chips to the same GSP image, but their booters
// differ. nvkm_gsp_load_fw still requests every file under the actual chip and version.
const AD102_BOOTER_LOAD: Blob = Blob {
    name: "booter_load",
    source: "nvidia/ad102/gsp/booter_load-570.144.bin",
    sha256: "8b293e19b637c5e22c87a2428d1c71bb13e0904e8a88ac6b3c6c1f2679c6e37a",
};
const AD102_BOOTER_UNLOAD: Blob = Blob {
    name: "booter_unload",
    source: "nvidia/ad102/gsp/booter_unload-570.144.bin",
    sha256: "975b85a14ded8e430d30f000c3c1afdd55c15dee04f35ff9dfd876acd7e67186",
};
const AD102_BOOTLOADER: Blob = Blob {
    name: "bootloader",
    source: "nvidia/ad102/gsp/bootloader-570.144.bin",
    sha256: "65ab2e6b6e0fca95365c4deac79a34582abcfeb15b6ae234138f22e7183118a8",
};
const GA102_BOOTER_LOAD: Blob = Blob {
    name: "booter_load",
    source: "nvidia/ga102/gsp/booter_load-570.144.bin",
    sha256: "4497e3eff7e95c774b8a569d17b27c08c9650158d10b229d2be81cdcad9a085b",
};
const GA102_BOOTER_UNLOAD: Blob = Blob {
    name: "booter_unload",
    source: "nvidia/ga102/gsp/booter_unload-570.144.bin",
    sha256: "8e63db5b78d7d3e349f20a2d11099c3d7109081393cb09ffc0a28133324ae009",
};
const GA102_BOOTLOADER: Blob = Blob {
    name: "bootloader",
    source: "nvidia/ga102/gsp/bootloader-570.144.bin",
    sha256: "82428f532240727e95bb3083fbaaba9b2cc7b937314323f2d546ce7245f27fad",
};
const GA102_GSP: Blob = Blob {
    name: "gsp",
    source: "nvidia/ga102/gsp/gsp-570.144.bin",
    sha256: "a8c3ebeed280323aedb51c061f321e73379cce7a9ae643a33dd03915df027f7f",
};
const GB202_BOOTLOADER: Blob = Blob {
    name: "bootloader",
    source: "nvidia/gb202/gsp/bootloader-570.144.bin",
    sha256: "d40b48e431d1707dc77af3605db358ed7a32ebfc2830eb74de2eddb4d3025071",
};
const GB202_FMC: Blob = Blob {
    name: "fmc",
    source: "nvidia/gb202/gsp/fmc-570.144.bin",
    sha256: "cb59a35c1d4bd1274d7267fd10243c29f843ff41c851b9cbd59f5af2ddd7fece",
};
const TU102_BOOTER_LOAD: Blob = Blob {
    name: "booter_load",
    source: "nvidia/tu102/gsp/booter_load-570.144.bin",
    sha256: "7bb181f544a942299bbf4642da6d9bb58bfed8459725094e2ace56647cd3ec8c",
};
const TU102_BOOTER_UNLOAD: Blob = Blob {
    name: "booter_unload",
    source: "nvidia/tu102/gsp/booter_unload-570.144.bin",
    sha256: "5c7f1aa37d045cc20bb81584a830e8dfa4483f1cd63943de83a58c4be19a1782",
};
const TU102_BOOTLOADER: Blob = Blob {
    name: "bootloader",
    source: "nvidia/tu102/gsp/bootloader-535.113.01.bin",
    sha256: "12e987b636c2f00fa40f42fd95097515c0817b158119c584049a37faf38f8f96",
};
const TU102_GSP: Blob = Blob {
    name: "gsp",
    source: "nvidia/tu102/gsp/gsp-570.144.bin",
    sha256: "3052aee2872182a14d8d7c069e3a14fe4642405894b24692c4aca4101dfb1809",
};
const TU116_BOOTER_LOAD: Blob = Blob {
    name: "booter_load",
    source: "nvidia/tu116/gsp/booter_load-570.144.bin",
    sha256: "9bd01804b4b91d92904e7735b025e07a3c935bc6fb92e3833e85c297546025b9",
};
const TU116_BOOTER_UNLOAD: Blob = Blob {
    name: "booter_unload",
    source: "nvidia/tu116/gsp/booter_unload-570.144.bin",
    sha256: "bf4a2b778722dde57850839bb9f7651ae29592ce85d6df4160d2d228ff430156",
};

pub fn standard(chip: &str) -> Option<&'static [Blob]> {
    Some(match chip {
        "tu102" | "tu104" | "tu106" => &[TU102_GSP, TU102_BOOTLOADER, TU102_BOOTER_LOAD, TU102_BOOTER_UNLOAD],
        "tu116" | "tu117" => &[TU102_GSP, TU102_BOOTLOADER, TU116_BOOTER_LOAD, TU116_BOOTER_UNLOAD],
        "ga102" | "ga103" | "ga104" | "ga106" | "ga107" => &[GA102_GSP, GA102_BOOTLOADER, GA102_BOOTER_LOAD, GA102_BOOTER_UNLOAD],
        "ad102" | "ad103" | "ad104" | "ad106" | "ad107" => &[GA102_GSP, AD102_BOOTLOADER, AD102_BOOTER_LOAD, AD102_BOOTER_UNLOAD],
        "gb202" | "gb203" | "gb205" | "gb206" | "gb207" => &[GA102_GSP, GB202_BOOTLOADER, GB202_FMC],
        _ => return None,
    })
}

pub const LICENSE: &str = "https://www.nvidia.com/en-us/drivers/nvidia-license/";
const PACKAGE: &str = "https://us.download.nvidia.com/XFree86/Linux-x86_64/580.196.11/NVIDIA-Linux-x86_64-580.196.11.run";
const PACKAGE_SHA: &str = "ffc99e852d31cc0d01d246a35374c8ff18035b4adb328ead4cd06ef878dac57e";
/// Where the archive starts in the package, and where `firmware/gsp_ga10x.bin` is in the unpacked archive.
const ARCHIVE_AT: u64 = 160_395;
const GSP_AT: u64 = 1024;
const GSP_BYTES: u64 = 74_999_792;

/// NVIDIA's MIT-licensed source, which holds the two small files as C arrays.
const SOURCE: &str = "https://download.nvidia.com/XFree86/NVIDIA-kernel-module-source/NVIDIA-kernel-module-source-580.196.11.tar.xz";
const SOURCE_SHA: &str = "9294efc38f0eda91b42cd226ecc7eab0f7ad6781970435592695f6b97dac031b";
const BOOT: &str = "g_bindata_kgspGetBinArchiveGspRmBoot_GB202.c";
const FMC_SOURCE: &str = "g_bindata_kgspGetBinArchiveGspRmFmcGfwProdSigned_GB202.c";

/// Whether the player accepted NVIDIA's license for what setup downloads into this folder.
pub struct License(pub PathBuf);

impl License {
    fn accepted_in(&self) -> PathBuf {
        self.0.join("license-accepted")
    }

    pub fn accepted(&self) -> bool {
        self.accepted_in().is_file()
    }

    pub fn accept(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.0)?;
        std::fs::write(self.accepted_in(), LICENSE)
    }
}

pub struct Firmware {
    root: PathBuf,
}

impl Firmware {
    pub fn of(settings: &Settings) -> Self {
        Self { root: super::nouveau::root(settings) }
    }

    pub fn folder(&self) -> PathBuf {
        self.root.join("firmware")
    }

    /// Where the driver switch writes the last firmware a small RTX 50 card did not start on, or the kernel it
    /// started on without the newer one.
    pub fn record(&self) -> PathBuf {
        self.root.join("firmware-start")
    }

    fn needed(&self) -> bool {
        std::fs::read_to_string(self.record()).is_ok_and(|record| record.trim() == STANDARD)
    }

    pub fn license(&self) -> License {
        License(self.folder())
    }

    /// Whether the card needs the newer firmware and the player has not accepted NVIDIA's license yet.
    pub fn asks(&self) -> bool {
        self.needed() && !self.license().accepted()
    }

    pub fn wanted(&self) -> bool {
        self.needed() && self.license().accepted()
    }

    pub fn present(&self) -> bool {
        FILES.iter().all(|(name, sha256)| sdk::verified(&self.folder().join(name), sha256))
    }

    pub fn supply(&self, files: &[Blob], reporter: &Reporter) -> Result<(), Failure> {
        let cache = self.folder().join("linux-firmware");
        std::fs::create_dir_all(&cache).at(cache.display())?;
        let temp = tempfile::tempdir_in(&cache).at(cache.display())?;
        let host = tool::host().join("lib/firmware");
        for file in files {
            let target = cache.join(file.sha256);
            if sdk::verified(&target, file.sha256) {
                continue;
            }
            let source = host.join(file.source);
            let part = temp.path().join(source.file_name().unwrap());
            if !local_blob(&source, &part, file.sha256) {
                let license = cache.join("LICENCE.nvidia");
                if !sdk::verified(&license, LICENCE_SHA) {
                    let copy = temp.path().join("LICENCE.nvidia");
                    sdk::fetch(&format!("{LINUX_FIRMWARE}/LICENSES/LICENCE.nvidia"), LICENCE_SHA, &copy, reporter)?;
                    std::fs::rename(copy, &license).at(license.display())?;
                }
                sdk::fetch(&format!("{LINUX_FIRMWARE}/{}", file.source), file.sha256, &part, reporter)?;
            }
            std::fs::rename(&part, &target).at(target.display())?;
        }
        Ok(())
    }

    pub fn fetch(&self, reporter: &Reporter) -> Result<(), Failure> {
        if self.present() {
            return Ok(());
        }
        let temp = tempfile::tempdir_in(&self.root).at(self.root.display())?;
        let temp = temp.path();
        reporter.installing(en("Downloading NVIDIA’s firmware…"));
        let (source, package) = (temp.join("source.tar.xz"), temp.join("package.run"));
        sdk::fetch(SOURCE, SOURCE_SHA, &source, reporter)?;
        sdk::fetch(PACKAGE, PACKAGE_SHA, &package, reporter)?;
        reporter.installing(en("Unpacking NVIDIA’s firmware…"));
        gsp(&package, &temp.join(GSP)).at(package.display())?;
        let mut unpack = Command::new("tar");
        unpack.arg("-xJf").arg(&source).arg("-C").arg(temp).args(["--strip-components=4", "--wildcards"]);
        tool::shows(unpack.args([BOOT, FMC_SOURCE].map(|file| format!("*/{file}"))), reporter).map_err(Failure::Source)?;
        for (source, name, make) in [(BOOT, BOOTLOADER, bootloader as fn(&str) -> Option<Vec<u8>>), (FMC_SOURCE, FMC, elf)] {
            let made = make(&std::fs::read_to_string(temp.join(source)).at(source)?);
            std::fs::write(temp.join(name), made.unwrap_or_default()).at(name)?;
        }
        for (name, sha256) in FILES {
            if !sdk::verified(&temp.join(name), sha256) {
                return Err(Failure::Fetch(format!("SHA-256 mismatch for {name}")));
            }
        }
        for (name, _) in FILES {
            std::fs::rename(temp.join(name), self.folder().join(name)).at(name)?;
        }
        Ok(())
    }
}

// A broken chip link can leave the original linux-firmware file intact. Use its uncompressed
// bytes because _request_firmware skips compressed files after ENOTDIR in the system folder.
fn local_blob(source: &Path, part: &Path, digest: &str) -> bool {
    if sdk::verified(source, digest) && std::fs::copy(source, part).is_ok() && sdk::verified(part, digest) {
        return true;
    }
    let unpack = || -> std::io::Result<()> {
        let file = File::open(source.with_extension("bin.zst"))?;
        let mut reader = zstd::stream::read::Decoder::new(file)?.take(100 << 20);
        std::io::copy(&mut reader, &mut File::create(part)?)?;
        Ok(())
    };
    unpack().is_ok() && sdk::verified(part, digest)
}

fn gsp(package: &Path, to: &Path) -> std::io::Result<()> {
    let mut package = File::open(package)?;
    package.seek(SeekFrom::Start(ARCHIVE_AT))?;
    let mut archive = zstd::stream::read::Decoder::new(package)?;
    std::io::copy(&mut archive.by_ref().take(GSP_AT), &mut std::io::sink())?;
    std::io::copy(&mut archive.take(GSP_BYTES), &mut File::create(to)?)?;
    Ok(())
}

/// The bytes of the C array whose name ends in `label`, unpacked if the comment above it says they are packed.
fn array(source: &str, label: &str) -> Option<Vec<u8>> {
    let (before, after) = source.split_once(&format!("_BINDATA_LABEL_{label}_data[] ="))?;
    let bytes: Vec<u8> = after
        .split_once("};")?
        .0
        .split("0x")
        .skip(1)
        .map(|byte| u8::from_str_radix(byte.get(..2)?, 16).ok())
        .collect::<Option<_>>()?;
    let about = before.rsplit_once("// COMPRESSION: ")?.1;
    if about.starts_with("NO") {
        return Some(bytes);
    }
    let size = about.split_once("DATA SIZE (bytes): ")?.1.lines().next()?.trim().parse().ok()?;
    let mut unpacked = vec![0; size];
    libdeflater::Decompressor::new().deflate_decompress(&bytes, &mut unpacked).ok()?;
    Some(unpacked)
}

fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The bootloader behind the header Nouveau reads it by (`nvfw_bin_hdr`), with its descriptor in between.
fn bootloader(source: &str) -> Option<Vec<u8>> {
    let (image, descriptor) = (array(source, "UCODE_IMAGE_PROD")?, array(source, "UCODE_DESC_PROD")?);
    let (at, size) = (24 + descriptor.len() as u32, image.len() as u32);
    let header = words(&[0x10de, 1, (at + size).next_multiple_of(256), 24, at, size]);
    Some([header, descriptor, image].concat())
}

/// The boot firmware as the 32-bit ELF file Nouveau reads it from: its hash, signature, key and image.
fn elf(source: &str) -> Option<Vec<u8>> {
    const HEADER: u32 = 52;
    const SECTION: u32 = 40;
    const NAMES: &[u8] = b"\0.shstrtab\0hash\0signature\0publickey\0image\0";
    // SHF_MASKPROC | SHF_MASKOS | SHF_OS_NONCONFORMING | SHF_ALLOC
    const FLAGS: u32 = 0xfff0_0102;
    let mut file = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
    file.extend(words(&[0, 1, 0, 0, HEADER, 0, HEADER, SECTION << 16, 6 | 1 << 16]));
    let mut at = HEADER + 6 * SECTION;
    file.extend(words(&[0; 10]));
    file.extend(words(&[1, 3, 0x20, 0, at, NAMES.len() as u32, 0, 0, 1, 1]));
    let mut data = NAMES.to_vec();
    for (name, label) in [(11, "UCODE_HASH"), (16, "UCODE_SIG"), (26, "UCODE_PKEY"), (36, "UCODE_IMAGE")] {
        data.resize(data.len().next_multiple_of(4), 0);
        at = HEADER + 6 * SECTION + data.len() as u32;
        let bytes = array(source, label)?;
        let crc = libdeflater::crc32(&bytes);
        file.extend(words(&[name, 1, FLAGS, 0, at, bytes.len() as u32, 0, crc, 4, 0]));
        data.extend(bytes);
    }
    data.resize(data.len().next_multiple_of(4), 0);
    file.extend(data);
    Some(file)
}
