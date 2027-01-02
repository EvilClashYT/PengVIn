use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use pengvin_core::config::en;
use pengvin_gpu::vk::cuda::{Architecture, Fatbin, Source, compiled_in, compiled_name};

use super::sdk::{Download, fetch};
use super::tool::{self, tool};
use crate::run::failure::{At, Failure};
use crate::run::{Reporter, child};

const PTXAS_SHA: &str = "7a1a5b652e5ef85c82b721d10672fc9a2dbaab44e9bd3c65a69517bf53998c35";
const PTXAS: &str = "https://developer.download.nvidia.com/compute/cuda/redist/cuda_nvcc/linux-x86_64/cuda_nvcc-linux-x86_64-12.9.86-archive.tar.xz";
const NEEDS: [tool::Need; 3] = [
    tool("curl", "curl", "curl", "curl"),
    tool("tar", "tar", "tar", "tar"),
    tool("xz", "xz", "xz", "xz-utils"),
];

pub struct Library<'a> {
    pub path: &'a Path,
    pub sha256: &'static str,
}

fn options(architecture: Architecture) -> &'static [&'static str] {
    match architecture {
        Architecture::Blackwell => &["--set-texmode-raw=true"],
        Architecture::Turing | Architecture::Ampere | Architecture::Ada => &[],
    }
}

/// Counts up when [`in_smaller_steps`] changes, so an RTX 20 gets its kernels anew.
const SMALLER_STEPS: u32 = 2;

fn list_of(library: &str, architecture: Architecture) -> String {
    format!("{}{UNROLLED}", plain_list_of(library, architecture))
}

const UNROLLED: &str = "-unrolled.txt";

fn plain_list_of(library: &str, architecture: Architecture) -> String {
    let made = match architecture {
        Architecture::Turing => format!("-steps{SMALLER_STEPS}"),
        _ if options(architecture).is_empty() => String::new(),
        _ => "-raw".to_owned(),
    };
    format!("{}{made}", &library[..16])
}

/// PengVIn from before Dec 29 2026 looks for the list under a name without `UNROLLED`. It runs the same kernels, and
/// experiments start such versions beside the current one, which cannot write here themselves.
pub fn list_for_older(dir: &Path, architecture: Architecture, library: &str) -> Result<(), Failure> {
    let folder = compiled_in(dir, architecture);
    let old = folder.join(format!("{}.txt", plain_list_of(library, architecture)));
    let Ok(list) = fs::read(folder.join(list_of(library, architecture))) else {
        return Ok(());
    };
    if fs::read(&old).is_ok_and(|had| had == list) {
        return Ok(());
    }
    // A version that starts meanwhile reads the whole list or none.
    let mut part = tempfile::NamedTempFile::new_in(&folder).at(folder.display())?;
    part.write_all(&list).at(part.path().display())?;
    part.persist(&old).map_err(|why| why.error).at(old.display())?;
    Ok(())
}

pub fn download() -> Download {
    Download { name: "ptxas.tar.xz".to_owned(), url: PTXAS.to_owned(), sha256: PTXAS_SHA }
}

pub fn ready(dir: &Path, architecture: Architecture, library: &str) -> bool {
    let folder = compiled_in(dir, architecture);
    fs::read_to_string(folder.join(list_of(library, architecture))).is_ok_and(|list| {
        list.lines().all(|line| {
            line.split_once(' ').is_some_and(|(name, bytes)| {
                fs::metadata(folder.join(compiled_name(name))).is_ok_and(|file| bytes.parse() == Ok(file.len()))
            })
        })
    })
}

struct Kernel {
    name: String,
    source: Vec<u8>,
}

fn sources(library: &Path, architecture: Architecture) -> Result<Vec<Kernel>, Failure> {
    let bytes = fs::read(library).at(library.display())?;
    let unreadable = || Failure::Build(format!("{}: a kernel has no source for {}", library.display(), architecture.series()));
    let sm = architecture.sm();
    let mut kernels: Vec<Kernel> = Vec::new();
    for fatbin in Fatbin::all(&bytes).filter(|fatbin| !fatbin.runs_on(sm)) {
        let name = fatbin.name();
        if kernels.iter().any(|kernel| kernel.name == name) {
            continue;
        }
        let (source, written_for) = fatbin.source(sm).ok_or_else(unreadable)?;
        let mut source = match source {
            Source::Text(text) => text,
            Source::Zstd(packed, size) => zstd::bulk::decompress(&packed, size).at(library.display())?,
        };
        if written_for > sm {
            source = retarget(source, written_for, sm).ok_or_else(unreadable)?;
        }
        source.truncate(source.iter().rposition(|&byte| byte != 0).map_or(0, |last| last + 1));
        let source = unroll(source).ok_or_else(unreadable)?;
        kernels.push(Kernel { name, source });
    }
    Ok(kernels)
}

fn retarget(source: Vec<u8>, from: u32, to: u32) -> Option<Vec<u8>> {
    let mut text = String::from_utf8(source).ok()?;
    let target = format!(".target sm_{from}");
    if !text.contains(&target) {
        return None;
    }
    if to < 80 {
        text = text
            .lines()
            .map(|line| in_smaller_steps(line).unwrap_or_else(|| line.to_owned()) + "\n")
            .collect();
    }
    Some(
        text.replacen(&target, &format!(".target sm_{to}"), 1)
            .into_bytes(),
    )
}

/// Split the wide matrix step (which may round the last bit differently) and packed conversions on Turing.
/// Widen each half exactly for min/max. Comparing and selecting instead loses the number when the second
/// operand is NaN and can choose the wrong sign of zero.
fn in_smaller_steps(line: &str) -> Option<String> {
    const WIDE: [&str; 4] = [
        "mma.sync.aligned.m16n8k16.",
        "max.f16",
        "min.f16",
        "cvt.rn.f16x2.f32",
    ];
    let code = line.split_once("//").map_or(line, |(code, _)| code);
    let (before, rest) = line.split_at(WIDE.iter().find_map(|name| code.find(name))?);
    // A predicate guards each instruction, never the scope or its register declarations.
    let (before, guard) = match before.rfind('@') {
        Some(at) if !before[at..].trim_end().contains(char::is_whitespace) => before.split_at(at),
        _ => (before, ""),
    };
    let (statement, after) = rest.split_once(';')?;
    let (name, operands) = statement.split_once(char::is_whitespace)?;
    let operands: Vec<&str> = operands
        .split(|c: char| c.is_whitespace() || "{},".contains(c))
        .filter(|word| !word.is_empty())
        .collect();
    let min_max = |to: &str, a: &str, b: &str| {
        let op = if name.starts_with("max") {
            "max"
        } else {
            "min"
        };
        format!(
            "{guard}cvt.f32.f16 %wide0, {a}; {guard}cvt.f32.f16 %wide1, {b}; \
             {guard}{op}.f32 %wide0, %wide0, %wide1; {guard}cvt.rn.f16.f32 {to}, %wide0;"
        )
    };
    let steps = match (name, operands.as_slice()) {
        (
            "mma.sync.aligned.m16n8k16.row.col.f16.f16.f16.f16",
            [d0, d1, a0, a1, a2, a3, b0, b1, c0, c1],
        ) => {
            let step = "mma.sync.aligned.m16n8k8.row.col.f16.f16.f16.f16";
            format!(
                ".reg .b32 %half<2>; {guard}{step} {{%half0,%half1}}, {{{a0},{a1}}}, {{{b0}}}, {{{c0},{c1}}}; \
                 {guard}{step} {{{d0},{d1}}}, {{{a2},{a3}}}, {{{b1}}}, {{%half0,%half1}};"
            )
        }
        ("max.f16" | "min.f16", [to, a, b]) => format!(".reg .f32 %wide<2>; {}", min_max(to, a, b)),
        ("max.f16x2" | "min.f16x2", [to, a, b]) => format!(
            ".reg .f32 %wide<2>; .reg .b16 %part<4>; \
             {guard}mov.b32 {{%part0,%part1}}, {a}; {guard}mov.b32 {{%part2,%part3}}, {b}; \
             {} {} {guard}mov.b32 {to}, {{%part0,%part1}};",
            min_max("%part0", "%part0", "%part2"),
            min_max("%part1", "%part1", "%part3"),
        ),
        ("cvt.rn.f16x2.f32", [to, high, low]) => format!(
            ".reg .b16 %part<2>; {guard}cvt.rn.f16.f32 %part0, {low}; {guard}cvt.rn.f16.f32 %part1, {high}; \
             {guard}mov.b32 {to}, {{%part0,%part1}};"
        ),
        _ => return None,
    };
    Some(format!("{before}{{ {steps} }}{after}"))
}

/// Frame generation's convolutions fetch their weights in loops of four steps, marked to stay loops. The compiler then
/// passes every weight through scratch memory, which takes half the time of the largest one. Without the mark it unrolls
/// them and keeps the weights in registers, with the same result.
fn unroll(source: Vec<u8>) -> Option<Vec<u8>> {
    Some(String::from_utf8(source).ok()?.replace(".pragma \"nounroll\";", "").into_bytes())
}

fn compiler(work: &Path, reporter: &Reporter) -> Result<(), Failure> {
    let file = download();
    let archive = work.join(&file.name);
    fetch(&file.url, file.sha256, &archive, reporter)?;
    tool::shows(
        Command::new("tar").arg("-xJf").arg(&archive).args(["--strip-components=1", "--wildcards", "*/bin/ptxas", "*/LICENSE"]).current_dir(work),
        reporter,
    )
    .map_err(Failure::Build)
}

/// Keeps the compiler itself, for kernels whose source only shows up while the title runs.
pub fn keep_compiler(to: &Path, reporter: &Reporter) -> Result<(), Failure> {
    tool::require("Apex NR", &NEEDS)?;
    reporter.installing(en("Downloading NVIDIA's kernel compiler…"));
    let folder = to.parent().unwrap();
    let work = tempfile::tempdir_in(folder).at(folder.display())?;
    compiler(work.path(), reporter)?;
    fs::rename(work.path().join("LICENSE"), to.with_extension("LICENSE")).at(to.display())?;
    fs::rename(work.path().join("bin/ptxas"), to).at(to.display())
}

pub fn build(
    dir: &Path,
    work: &Path,
    architecture: Architecture,
    libraries: &[Library],
    reporter: &Reporter,
) -> Result<(), Failure> {
    let missing: Vec<_> = libraries.iter().filter(|library| !ready(dir, architecture, library.sha256)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    tool::require("DLSS", &NEEDS)?;
    reporter.installing(en("Downloading NVIDIA's kernel compiler…"));
    compiler(work, reporter)?;
    let to = compiled_in(dir, architecture);
    let made = compiled_in(work, architecture);
    for folder in [&to, &made] {
        fs::create_dir_all(folder).at(folder.display())?;
    }
    fs::copy(work.join("LICENSE"), to.join("LICENSE")).at(to.display())?;
    for library in missing {
        let kernels = sources(library.path, architecture)?;
        reporter.installing_named(en("Compiling DLSS kernels for {name}…"), architecture.series());
        let next = AtomicUsize::new(0);
        let list = Mutex::new(Vec::new());
        let failed = Mutex::new(None);
        let workers = std::thread::available_parallelism().map_or(2, |all| (all.get() / 2).clamp(1, 8));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    while let Some(kernel) = kernels.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if child::stopped() || failed.lock().unwrap().is_some() {
                            return;
                        }
                        match compile(work, &made, architecture, kernel) {
                            Ok(bytes) => list.lock().unwrap().push(format!("{} {bytes}\n", kernel.name)),
                            Err(why) => *failed.lock().unwrap() = Some(why),
                        }
                    }
                });
            }
        });
        if child::stopped() {
            return Err(Failure::Build("Installation cancelled".into()));
        }
        if let Some(why) = failed.into_inner().unwrap() {
            return Err(why);
        }
        for kernel in &kernels {
            let name = compiled_name(&kernel.name);
            fs::rename(made.join(&name), to.join(&name)).at(to.display())?;
        }
        let list = list.into_inner().unwrap().concat();
        fs::write(to.join(list_of(library.sha256, architecture)), list).at(to.display())?;
        list_for_older(dir, architecture, library.sha256)?;
    }
    Ok(())
}

fn compile(work: &Path, to: &Path, architecture: Architecture, kernel: &Kernel) -> Result<u64, Failure> {
    let source = work.join(format!("{}.ptx", kernel.name));
    let compiled = to.join(compiled_name(&kernel.name));
    fs::write(&source, &kernel.source).at(source.display())?;
    let out = Command::new(work.join("bin/ptxas"))
        .args(["-m64", "-O3", &format!("-arch=sm_{}", architecture.sm())])
        .args(options(architecture))
        .arg("-o")
        .arg(&compiled)
        .arg(&source)
        .output()
        .at("ptxas")?;
    fs::remove_file(&source).at(source.display())?;
    if !out.status.success() {
        return Err(Failure::Build(format!("DLSS kernel {}: {}", kernel.name, String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(fs::metadata(&compiled).at(compiled.display())?.len())
}
