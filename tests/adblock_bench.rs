use std::time::Instant;

use gunwale::adblock::{AdBlocker, ContentFilter, ResourceType, RuleEngine};

#[test]
#[ignore]
fn adblock_hot_path_microbench() {
    let engine = RuleEngine::builtin();
    let blocker = AdBlocker::new(true, &["paused.example.com".to_string()]);
    // Warm up lazy init
    let _ = blocker.check(
        "https://securepubads.g.doubleclick.net/tag/js/gpt.js",
        "https://news.example.com/article",
        ResourceType::Script,
    );

    let cases: &[(&str, &str, ResourceType)] = &[
        ("https://news.example.com/static/app.js", "https://news.example.com/article", ResourceType::Script),
        ("https://news.example.com/img/hero.webp", "https://news.example.com/article", ResourceType::Image),
        ("https://cdn.news.example.com/styles/main.css", "https://news.example.com/article", ResourceType::Stylesheet),
        ("https://fonts.gstatic.com/s/inter/v12/a.woff2", "https://news.example.com/article", ResourceType::Font),
        ("https://securepubads.g.doubleclick.net/tag/js/gpt.js", "https://news.example.com/article", ResourceType::Script),
        ("https://www.google-analytics.com/analytics.js", "https://news.example.com/article", ResourceType::Script),
        ("https://c.statcounter.com/t.png", "https://news.example.com/article", ResourceType::Image),
        ("https://statcounter.com/css/main.css", "https://gs.statcounter.com/", ResourceType::Stylesheet),
        ("https://api.github.com/repos/x/y", "https://github.com/x/y", ResourceType::Xhr),
        ("https://static.hotjar.com/c/hotjar-1.js", "https://paused.example.com/page", ResourceType::Script),
    ];

    let iters = 10_000usize;
    let total_calls = iters * cases.len();

    let t0 = Instant::now();
    let mut blocked_e = 0usize;
    for _ in 0..iters {
        for &(u, s, k) in cases {
            if engine.should_block(u, s, k) {
                blocked_e += 1;
            }
        }
    }
    let dt_engine = t0.elapsed();

    let t1 = Instant::now();
    let mut blocked_b = 0usize;
    for _ in 0..iters {
        for &(u, s, k) in cases {
            if blocker.check(u, s, k) {
                blocked_b += 1;
            }
        }
    }
    let dt_blocker = t1.elapsed();

    let engine_us = dt_engine.as_secs_f64() * 1_000_000.0 / total_calls as f64;
    let blocker_us = dt_blocker.as_secs_f64() * 1_000_000.0 / total_calls as f64;
    println!(
        "ADBLOCK_BENCH calls={total_calls} engine_us={engine_us:.3} blocker_us={blocker_us:.3} blocked_e={blocked_e} blocked_b={blocked_b}"
    );
}
