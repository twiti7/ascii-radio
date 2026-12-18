# Playback measurements

## Windows GNU baseline, 2026-12-18

Measured with Rust 1.100.1, x86-64, release profile, Realtek F32 stereo output at 48 kHz. Each mode ran twice in separate 12-second test processes. Run 2 includes the MP3/ADTS alignment fix. Both runs used WAV. Sampling started after two seconds and covered 36 intervals of about 250 ms. CPU is process CPU time divided by elapsed time, with 100% equal to one logical core. Memory is the mean process working set.

| Mode | Run | CPU | Working set | Draws in 12 s |
|---|---:|---:|---:|---:|
| Stopped | 1 | 1.38% | 12.96 MiB | 1 |
| Stopped | 2 | 1.32% | 13.34 MiB | 1 |
| Spectrum Bars | 1 | 6.18% | 14.19 MiB | 353 |
| Spectrum Bars | 2 | 6.59% | 14.18 MiB | 351 |
| Eco Minimal | 1 | 2.60% | 14.16 MiB | 86 |
| Eco Minimal | 2 | 1.62% | 14.10 MiB | 86 |

The test exercises the player, analyzer and UI frame loop using a 120 × 36 Ratatui test terminal and a three-station list. A loopback server in the test process delivers silent 48 kHz stereo WAV in 20 ms blocks during playback. Output stays muted. The figures include the server and test harness. They exclude terminal emulator rendering, internet variability and compressed audio decoding. Use the same setup for comparisons and repeat measurements to account for scheduling noise.

## Callback

A release test with 512 calls of 256 frames at 44.1 kHz during EQ and Loudness transitions measured a median of 11.3 µs, a 99th percentile of 16.1 µs and a maximum of 28.4 µs. Timing is informational. A thread-local allocation counter measured zero Rust heap allocations during rendering for 64, 128, 256, 512, 1024, 2047, 2048, 2049, 4096 and 8192 frames at 44.1, 48, 88.2, 96, 176.4 and 192 kHz.

At volume 50%, the ±0.8 input test reached ±0.2 output. The largest adjacent sample step across a partial underrun, silence and resumption was 0.003125. The separate device check reopens the default CPAL output after a simulated error and a 30-second clock jump and checks that queued silence drains. Listening quality and physical hot-plug behavior still require manual checks.

## Reproduction

Run in PowerShell from the repository root with LLVM-MinGW on PATH. The script writes per-mode logs under `target`.

```powershell
$env:RUSTFLAGS="-C link-self-contained=yes -C linker=clang -C link-arg=-fuse-ld=lld"
$binary = cargo test --release --locked --lib --no-run --message-format=json |
  ForEach-Object { ConvertFrom-Json -InputObject $_ } |
  Where-Object { $_.executable -and $_.profile.test -and $_.target.name -eq 'ascii_radio' } |
  Select-Object -ExpandProperty executable -First 1
if (!$binary) { throw 'Release test binary missing' }
foreach ($mode in 'idle','spectrum','eco') {
  $env:ASCII_RADIO_MEASURE=$mode
  $process=Start-Process -FilePath $binary -ArgumentList '--ignored','--exact','app::tests::measure_playback_resources','--nocapture' -WindowStyle Hidden -PassThru -RedirectStandardOutput "target/$mode-out.txt" -RedirectStandardError "target/$mode-err.txt"
  $null=$process.Handle
  Start-Sleep -Seconds 2
  $process.Refresh()
  $cpu=$process.TotalProcessorTime.TotalSeconds
  $timer=[Diagnostics.Stopwatch]::StartNew()
  $memory=foreach ($i in 1..36) {
    Start-Sleep -Milliseconds 250
    $process.Refresh()
    $process.WorkingSet64 / 1MB
  }
  $percent=100*($process.TotalProcessorTime.TotalSeconds-$cpu)/$timer.Elapsed.TotalSeconds
  $process.WaitForExit()
  Get-Content "target/$mode-err.txt"
  if (!(Select-String -Quiet -SimpleMatch -Path "target/$mode-out.txt" -Pattern 'test result: ok. 1 passed')) {throw "Measurement failed for $mode"}
  '{0}: CPU {1:N2}%, mean working set {2:N2} MiB' -f $mode,$percent,($memory | Measure-Object -Average).Average
}

cargo test --release --locked --lib audio::output -- --nocapture --test-threads=1
cargo test --release --locked --lib reopen_after_device_error -- --ignored
```
