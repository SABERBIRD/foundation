//! The few numpy operations whose exact results the graphs depend on, written to give numpy's numbers:
//! float32 sums are pairwise like numpy's, quantiles use numpy's default ("linear") formula.

/// numpy's pairwise float32 sum (`FLOAT_pairwise_sum`).
pub fn pairwise_sum_f32(a: &[f32]) -> f32 {
    let n = a.len();
    if n < 8 {
        let mut res = 0.0f32;
        for x in a {
            res += x;
        }
        res
    } else if n <= 128 {
        let mut r = [0f32; 8];
        r.copy_from_slice(&a[..8]);
        let mut i = 8;
        while i < n - (n % 8) {
            for j in 0..8 {
                r[j] += a[i + j];
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            res += a[i];
            i += 1;
        }
        res
    } else {
        let mut n2 = n / 2;
        n2 -= n2 % 8;
        pairwise_sum_f32(&a[..n2]) + pairwise_sum_f32(&a[n2..])
    }
}

/// `(a * b).sum()` of two float32 vectors, as numpy computes it.
pub fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    let products: Vec<f32> = a.iter().zip(b).map(|(x, y)| x * y).collect();
    pairwise_sum_f32(&products)
}

/// numpy's pairwise float64 sum, for sums whose order matters.
pub fn pairwise_sum_f64(a: &[f64]) -> f64 {
    let n = a.len();
    if n < 8 {
        let mut res = 0.0;
        for x in a {
            res += x;
        }
        res
    } else if n <= 128 {
        let mut r = [0f64; 8];
        r.copy_from_slice(&a[..8]);
        let mut i = 8;
        while i < n - (n % 8) {
            for j in 0..8 {
                r[j] += a[i + j];
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            res += a[i];
            i += 1;
        }
        res
    } else {
        let mut n2 = n / 2;
        n2 -= n2 % 8;
        pairwise_sum_f64(&a[..n2]) + pairwise_sum_f64(&a[n2..])
    }
}

fn indexes(n: usize, q: f64) -> (usize, usize, f64) {
    let virtual_index = (n as f64 * q + (1.0 - q)) - 1.0;
    let last = n as f64 - 1.0;
    if virtual_index >= last {
        return (n - 1, n - 1, virtual_index - virtual_index.floor());
    }
    if virtual_index < 0.0 {
        return (0, 0, 0.0);
    }
    let previous = virtual_index.floor();
    (
        previous as usize,
        previous as usize + 1,
        virtual_index - previous,
    )
}

/// `np.quantile(values, q)` of float64 values ("linear").
pub fn quantile(values: &[f64], q: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    quantile_sorted(&sorted, q)
}

pub fn quantile_sorted(sorted: &[f64], q: f64) -> f64 {
    let (lo, hi, gamma) = indexes(sorted.len(), q);
    let (a, b) = (sorted[lo], sorted[hi]);
    let diff = b - a;
    if gamma >= 0.5 {
        b - diff * (1.0 - gamma)
    } else {
        a + diff * gamma
    }
}

/// `np.quantile(values, q)` of float32 values with a Python float `q`: the arithmetic stays float32.
pub fn quantile_f32(values: &[f32], q: f64) -> f32 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let (lo, hi, gamma) = indexes(sorted.len(), q);
    let (a, b) = (sorted[lo], sorted[hi]);
    let diff = b - a;
    if gamma >= 0.5 {
        b - diff * ((1.0 - gamma) as f32)
    } else {
        a + diff * (gamma as f32)
    }
}

/// `np.median` of float64 values.
pub fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

/// `np.searchsorted(sorted, x)` (left side).
pub fn searchsorted(sorted: &[f64], x: f64) -> usize {
    sorted.partition_point(|v| *v < x)
}
