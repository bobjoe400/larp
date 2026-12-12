//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
    }
}

/// `0`, `off`, `false` or `no` leaves the console sampler's second LOD bias
/// out of the host's sampler, as before the switch existed ([`console`]).
const SECOND_BIAS: &str = "LARP_SAMPLER_SECOND_BIAS";

/// Whether [`SECOND_BIAS`]'s value has the second bias taken: unless it is
/// an off word; a value that is no switch word warns and is on.
fn second_bias(value: Option<&std::ffi::OsStr>) -> bool {
    const WORDS: [&str; 8] = ["0", "off", "false", "no", "1", "on", "true", "yes"];
    !matches!(larp_core::switch::word_in(SECOND_BIAS, value, &WORDS), Some("0" | "off" | "false" | "no"))
}

/// [`second_bias`] of the environment, read once.
fn second_bias_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = second_bias(std::env::var_os(SECOND_BIAS).as_deref());
        if !on {
            tracing::info!("samplers: {SECOND_BIAS} is off: a console sampler's second LOD bias is left out");
        }
        on
    })
}

/// The host sampler's one LOD bias for the console's two: their sum, as the
/// hardware adds both to a sample's level, within the host's range
/// (`D3D12_MIP_LOD_BIAS_MIN`, `_MAX`); the first alone where the sum is no
/// number.
fn host_bias(first: f32, second: f32) -> f32 {
    let sum = first + second;
    if sum.is_finite() { sum.clamp(-16.0, 15.99) } else { first }
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
///
/// Both biases go into the host's one ([`host_bias`]). The title leaves the
/// first 0 and writes its samplers' bias to the second: with it the bias it
/// lowers its samplers by while it renders under the output's size
/// (`log2(render / output) - 1`: -2 at half, -1.585 at the two thirds of its
/// own upscaler), so that a texture is read at the level the output needs.
/// Without it every such texture is read two levels coarser at half size
/// than the title asks for: leaves' cut-outs merge into patches and a
/// surface gets its detail at a quarter of the distance.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    let desc = console_with(words, second_bias_on());
    let second = f32::from_bits(words[12]);
    if second != 0.0 {
        // The first few, for the log: the title makes its samplers again
        // when its bias changes (a change of the render size).
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        use std::sync::atomic::Ordering::Relaxed;
        if LAST.swap(words[12], Relaxed) != words[12] && SAID.fetch_add(1, Relaxed) < 12 {
            tracing::info!(
                "samplers: a console sampler with a second LOD bias of {second:.3} (first {:.3}): the host's sampler \
                 takes {:.3} ({SECOND_BIAS}=0 leaves the second out)",
                f32::from_bits(words[11]),
                desc.MipLODBias
            );
        }
    }
    desc
}

/// [`console`], with the second bias or without it.
fn console_with(words: &[u32; 27], second: bool) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: host_bias(f(11), if second { f(12) } else { 0.0 }),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

#[cfg(test)]
mod tests {
    use super::{console_with, host_bias, second_bias};
    use std::ffi::OsStr;

    /// A console sampler description with these two biases.
    fn words(first: f32, second: f32) -> [u32; 27] {
        let mut words = [0u32; 27];
        words[11] = first.to_bits();
        words[12] = second.to_bits();
        words
    }

    #[test]
    fn the_console_samplers_two_biases_are_the_hosts_one() {
        // The title's samplers at half size and at its own upscaler's two thirds.
        assert_eq!(console_with(&words(0.0, -2.0), true).MipLODBias, -2.0);
        assert_eq!(console_with(&words(0.0, -1.585), true).MipLODBias, -1.585);
        assert_eq!(console_with(&words(0.5, -2.0), true).MipLODBias, -1.5);
        assert_eq!(console_with(&words(-0.75, 0.0), true).MipLODBias, -0.75);
    }

    #[test]
    fn without_the_second_bias_the_first_is_the_hosts() {
        assert_eq!(console_with(&words(0.0, -2.0), false).MipLODBias, 0.0);
        assert_eq!(console_with(&words(0.5, -2.0), false).MipLODBias, 0.5);
    }

    #[test]
    fn the_hosts_bias_stays_in_its_range() {
        assert_eq!(host_bias(-10.0, -10.0), -16.0);
        assert_eq!(host_bias(10.0, 10.0), 15.99);
        assert_eq!(host_bias(1.0, f32::NAN), 1.0);
        assert_eq!(host_bias(1.0, f32::INFINITY), 1.0);
    }

    #[test]
    fn the_second_bias_is_taken_unless_an_off_word() {
        let said = |value: &str| second_bias(Some(OsStr::new(value)));
        assert!(second_bias(None));
        for on in ["", "1", "on", " TRUE ", "yes", "both"] {
            assert!(said(on), "{on:?}");
        }
        for off in ["0", "off", " Off\r\n", "false", "no"] {
            assert!(!said(off), "{off:?}");
        }
    }
}
