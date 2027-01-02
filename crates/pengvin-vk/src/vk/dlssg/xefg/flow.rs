use super::{
    bridge::{Dispatch, Op, View},
    programs::{Kernel, Program, TRANSLATED},
    *,
};

pub(super) const OUTPUT: usize = usize::MAX;

pub(super) struct Motion {
    pub input: usize,
    pub depth: usize,
    pub grid: [u32; 3],
    splat: [f32; 2],
    reconstruct: [f32; 2],
}

fn buffer(d: &Dispatch, binding: u32) -> Option<usize> {
    d.kernel
        .program
        .bindings
        .iter()
        .zip(&d.views)
        .find_map(|(&(slot, kind), view)| {
            (slot == binding && kind == VK_DESCRIPTOR_TYPE_STORAGE_BUFFER).then_some(view.index)
        })
}

/// The matrix unit's graph has its own forms of the projection and the reconstruction, which come translated and are
/// numbered as they come. They take the same constants as the archive's, and no other translated program of it has as many.
fn translated(d: &Dispatch, constants: u32) -> bool {
    d.kernel.program.id >= TRANSLATED && !d.kernel.matrix && d.kernel.program.push == constants
}

fn projects(d: &Dispatch) -> bool {
    matches!(d.kernel.program.id, 7456 | 7463) || translated(d, 40)
}

/// The buffer the projection writes. The archive's programs have it at 64, a translated one at 64 or 72.
fn projected(d: &Dispatch) -> Option<usize> {
    buffer(d, 64).or_else(|| buffer(d, 72).filter(|_| translated(d, 40)))
}

/// Whether `d` leaves the optical flow in `flow`.
fn resolves(d: &Dispatch, flow: usize) -> bool {
    let program = d.kernel.program;
    if d.kernel.matrix {
        let written = |(&(_, kind), view): (&(u32, VkDescriptorType), &View)| kind == VK_DESCRIPTOR_TYPE_STORAGE_IMAGE && view.index == flow;
        return program.bindings.iter().zip(&d.views).any(written);
    }
    program.id == 7470 && buffer(d, 64) == Some(flow)
}

impl Motion {
    pub fn split(ops: &mut [Op]) -> Result<(&[Op], &mut [Op], Self), String> {
        let at = ops
            .iter()
            .position(|op| matches!(op, Op::Run(d) if projects(d)))
            .ok_or("XeFG: missing motion projection")?;
        let (shared, frames) = ops.split_at_mut(at);
        let [Op::Run(splat), Op::Run(reconstruct), rest @ ..] = &*frames else {
            return Err("XeFG: missing reconstruction".into());
        };
        let matrix = translated(splat, 40) && translated(reconstruct, 204);
        if !matrix
            && !matches!(
                (splat.kernel.program.id, reconstruct.kernel.program.id),
                (7456, 7444 | 7423) | (7463, 7420 | 7417) | (_, 7421 | 7430)
            )
        {
            return Err("XeFG: unsupported reconstruction kernels".into());
        }
        let input = reconstruct.views[0].index;
        let depth = projected(splat).ok_or("XeFG: missing projected depth")?;
        let p = &reconstruct.push;
        let last = shared.iter().rev().find(|op| !(matrix && matches!(op, Op::Write(..))));
        let resolved = matches!(last, Some(Op::Run(d)) if resolves(d, input));
        // Only the reconstruction may read the flow: it is the one that gets each frame's own.
        let read_again = matrix && rest.iter().any(|op| match op {
            Op::Run(d) => d.kernel.program.bindings.iter().zip(&d.views).any(|(&(_, kind), v)| kind != VK_DESCRIPTOR_TYPE_SAMPLER && v.index == input),
            Op::Clear(i) | Op::Write(i, ..) => *i == input,
        });
        let cleared = shared
            .iter()
            .any(|op| matches!(op, Op::Clear(i) if *i == depth));
        if !resolved
            || !cleared
            || read_again
            || buffer(reconstruct, 8) != Some(depth)
            || p[50] != 0.5f32.to_bits()
            || p[36] == 0
            || p[37] == 0
            || p[36] > p[46]
        {
            return Err("XeFG: unsupported multi-frame graph".into());
        }
        let motion = Self {
            input,
            depth,
            grid: [p[36], p[37], p[46]],
            splat: [splat.push[4], splat.push[5]].map(f32::from_bits),
            reconstruct: [p[20], p[21]].map(f32::from_bits),
        };
        Ok((shared, frames, motion))
    }

    pub fn bytes(&self) -> u64 {
        let [_, height, stride] = self.grid;
        (u64::from(height) * u64::from(stride)).saturating_mul(8)
    }

    pub fn pass(&self) -> Op {
        static PROGRAM: OnceLock<Program> = OnceLock::new();
        let program = PROGRAM.get_or_init(|| Program {
            id: u32::MAX,
            words: builtin!("flow"),
            push: 16,
            typed: true,
            bindings: vec![
                (0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER),
                (1, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER),
            ],
        });
        let kernel = Arc::new(Kernel {
            program,
            slots: Vec::new(),
            sampler: None,
            matrix: false,
        });
        let [w, h, _] = self.grid;
        let mut push = [0; 64];
        push[..3].copy_from_slice(&self.grid);
        Op::Run(Box::new(Dispatch {
            kernel,
            groups: [w.div_ceil(8), h.div_ceil(8), 1],
            views: [self.input, OUTPUT]
                .map(|index| View {
                    index,
                    ..View::default()
                })
                .into_iter()
                .collect(),
            push,
        }))
    }

    pub fn position(&self, frames: &mut [Op], pass: &mut Op, t: f32) {
        let ([Op::Run(splat), Op::Run(reconstruct), ..], Op::Run(flow)) = (frames, pass) else {
            unreachable!()
        };
        let scale = |v: f32| (v * (2.0 * (1.0 - t))).to_bits();
        splat.push[4..6].copy_from_slice(&self.splat.map(scale));
        reconstruct.push[20..22].copy_from_slice(&self.reconstruct.map(scale));
        reconstruct.push[50] = t.to_bits();
        reconstruct.views[0].index = if t == 0.5 { self.input } else { OUTPUT };
        flow.push[3] = t.to_bits();
    }
}
