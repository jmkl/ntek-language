use std::hint::black_box;
use std::time::Instant;

// Sample compute-heavy workload (prime counting up to `limit`)
fn count_primes(limit: u64) -> u64 {
    let mut count = 0;
    for n in 2..=limit {
        let mut is_prime = true;
        let mut d = 2;
        while d * d <= n {
            if n % d == 0 {
                is_prime = false;
                break;
            }
            d += 1;
        }
        if is_prime {
            count += 1;
        }
    }
    count
}

fn main() {
    let limit = 200_000;
    let iterations = 20;

    // 1. Warmup (stabilizes CPU frequency and caches)
    for _ in 0..3 {
        black_box(count_primes(black_box(limit)));
    }

    // 2. Measure
    let start = Instant::now();
    for _ in 0..iterations {
        black_box(count_primes(black_box(limit)));
    }
    let elapsed = start.elapsed();

    println!("Total time ({iterations} runs): {elapsed:?}");
    println!("Average per run: {:?}", elapsed / iterations);
}
