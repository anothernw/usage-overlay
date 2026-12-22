# Usage Overlay

Overlay Windows yang ringan untuk melihat **sisa kuota Claude, Codex, dan Gemini (Antigravity)** tanpa membuka aplikasinya satu per satu. Ditulis dengan Rust dan Win32 langsung, tanpa webview.

![Panel lengkap](docs/panel.png)

Mode ringkas, satu baris per agent:

![Mode ringkas](docs/ringkas.png)

> **English:** A lightweight always-on-top Windows overlay showing the remaining Claude, Codex, and Gemini (Antigravity) quota. It asks each vendor's own installed client for the numbers and never reads your login tokens. The interface is in Indonesian. Download `usage-overlay.exe` from the [latest release](https://github.com/anothernw/usage-overlay/releases/latest) and run it. Issues in English are welcome.

## Fitur

- Sisa limit 5 jam dan mingguan beserta waktu resetnya
- Warna sesuai sisa kuota: hijau (50% ke atas), kuning (20–49%), merah (di bawah 20%)
- Mode ringkas, pengaturan opasitas, dan klik tembus
- Ikon tray berbentuk cincin yang menunjukkan sisa kuota terendah
- Ringan: satu file exe sekitar 600 KB, memori privat sekitar 3 MB

## Yang dibutuhkan

- Windows 10 atau 11, 64-bit
- Minimal satu agent berikut, terpasang dan **sudah login**:

| Agent | Sumber yang dikenali |
| --- | --- |
| Claude | Claude Code CLI atau ekstensi VS Code, dengan akun langganan |
| Codex | Aplikasi desktop, ekstensi VS Code, atau CLI bila `codex.exe` ada di PATH (instalasi npm mungkin perlu `codex_path`) |
| Gemini | `agy` 1.5.22 ke atas, dari Antigravity CLI atau ekstensi VS Code, login dengan akun Google |

Agent yang tidak terpasang tidak ditampilkan. Antigravity versi desktop saja belum didukung, karena tidak ada cara resmi untuk membaca kuotanya.

## Instalasi

1. Unduh `usage-overlay.exe` dari [rilis terbaru](https://github.com/anothernw/usage-overlay/releases/latest).
2. Simpan di folder tetap, misalnya `C:\Tools\UsageOverlay\`, lalu jalankan. Tidak ada yang perlu dipasang.

Exe ini tidak ditandatangani secara digital, jadi Windows SmartScreen mungkin menampilkan peringatan. Pilih **More info → Run anyway** bila Anda memercayainya, cocokkan SHA-256-nya dengan yang tertulis di halaman rilis, atau bangun sendiri dari kode sumber.

### Membangun dari kode sumber

Pasang [Rust](https://rustup.rs) dan Git, lalu jalankan:

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
git clone https://github.com/anothernw/usage-overlay.git
cd usage-overlay
cargo +stable-x86_64-pc-windows-gnu build --release
```

Toolchain GNU tidak memerlukan Visual Studio. Toolchain MSVC belum diuji.

Hasilnya ada di `target\release\usage-overlay.exe`.

## Pemakaian

| Tindakan | Hasil |
| --- | --- |
| Seret panel | Memindahkan panel |
| Klik dua kali | Memperbarui data sekarang |
| Klik kanan panel atau ikon tray | Membuka menu |
| Tombol − atau □ | Beralih antara mode ringkas dan lengkap |
| Tombol × | Menutup panel, aplikasi tetap berjalan |
| Klik ikon tray | Menampilkan atau menyembunyikan panel |

- Untuk menghentikan aplikasi, pilih **Keluar** di menu.
- **Klik tembus** meneruskan klik pada isi panel ke aplikasi di bawahnya. Baris atas tetap bisa diklik, diseret, dan diklik kanan untuk mematikannya.
- **Jalankan saat Windows mulai** mendaftarkan lokasi exe saat itu. Bila file dipindah, matikan lalu nyalakan lagi.

## Konfigurasi

Buka lewat menu **Buka folder konfigurasi** (`%APPDATA%\UsageOverlay\config.json`). Keluar dari aplikasi sebelum mengeditnya.

| Kunci | Keterangan |
| --- | --- |
| `interval_minutes` | Jeda pembaruan dalam menit, bawaan 5 |
| `claude_path`, `codex_path`, `gemini_path` | Lokasi exe agent bila tidak terdeteksi otomatis. Tulis `\` sebagai `\\` |

## Privasi dan cara kerja

Aplikasi ini tidak membaca, menyimpan, atau mengirim token login, dan tidak membuat koneksi jaringan sendiri. Angka kuota diminta lewat klien resmi yang sudah terpasang:

| Agent | Perintah |
| --- | --- |
| Claude | `claude -p "/usage"` |
| Codex | `codex app-server`, metode `account/rateLimits/read` |
| Gemini | `agy usage` |

Perintah Claude tidak memakai token. Bila versi Claude Code tertentu memperlakukan `/usage` sebagai prompt biasa, aplikasi berhenti memanggil Claude sampai dijalankan ulang agar kuota tidak terpakai.

## Pemecahan masalah

Jalankan perintah ini di folder exe untuk melihat agent yang ditemukan dan data yang terbaca:

```powershell
.\usage-overlay.exe --dump | more
```

- **"tidak ditemukan"**: isi lokasi exe agent di `config.json`.
- **Status merah**: pastikan agent sudah login dan versinya terbaru. Jam di sebelahnya adalah waktu data terakhir yang berhasil diambil.
- **Label atau tanggal aneh**: format keluaran agent mungkin berubah. Silakan laporkan.

## Masukan dan kontribusi

Laporan bug dan usulan fitur diterima di [Issues](https://github.com/anothernw/usage-overlay/issues). Sertakan versi Windows, versi agent, dan hasil `--dump`. Hasil itu tidak berisi token, tetapi lokasi file bisa memuat nama pengguna Windows, jadi samarkan bila perlu.

Untuk pull request, pastikan perintah ini lolos:

```powershell
cargo fmt --check
cargo clippy --all-targets
cargo test
```

| File | Isi |
| --- | --- |
| `src/providers.rs` | Pencarian agent, pengambilan data, dan parser |
| `src/render.rs` | Tata letak dan gambar panel |
| `src/main.rs` | Jendela, tray, menu, dan jadwal pembaruan |
| `src/config.rs`, `src/time.rs` | Pengaturan dan waktu lokal |
| `build.rs` | Menanam ikon ke dalam exe |

## Lisensi

[MIT](LICENSE)

---

Proyek independen, tidak berafiliasi dengan Anthropic, OpenAI, atau Google. Nama produk adalah milik pemiliknya masing-masing.
