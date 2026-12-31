<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/splash.svg">
    <img src="assets/logo-light.svg" alt="WingVIn" width="460">
  </picture>
</p>

<h1 align="center">WingVIn</h1>

<p align="center">
  PengVIn with wings: the Windows port
</p>

## Note

WingVIn is PengVIn (`rad:z2K8fticzSEZb5PF9YDFk2GHY3V3b`) for Windows. It follows PengVIn's own changes closely and still
builds for Linux. It plays your own dump of the title; nothing of the title is in here or comes with it.

It is a port of its own: please don't take its problems to PengVIn.

Help, bug reports and news: the [WingVIn server on Fluxer](https://fluxer.gg/ZAzdg4Gb).

WingVIn's maintainer is `maxwell_wingvin#3738` on Fluxer.

## Requirements

- Windows 10 22H2 or Windows 11, 64-bit, with an AVX2-capable CPU and 32 GB of memory.
  16 GB works too, at a lower frame rate.
- AMD, RDNA 2, 3 or 4, with a recent Adrenalin driver and Resizable BAR (Smart Access Memory) switched on in the BIOS.
  Played on all three.
- About 10 GB of free space beside the title, best on an SSD.

NVIDIA cards are not supported: the game does not start on one.

## Install

**[Download WingVIn for Windows](https://git.gtahub.st/wingvindev/WingVIn/releases/latest)**: take
`WingVIn-windows-x64.zip` there. No account and no Git needed.

1. Unpack the ZIP into a folder you can write to, not under "Program Files".
2. Start `WingVIn.exe` and choose the folder of your dump. Windows may warn of an unknown program, as WingVIn has no paid
   certificate: "More info", then "Run anyway".
3. Press Play. The first start prepares every shader once, which takes a few minutes. Later starts use them again.

Nothing is installed into Windows. Saves, settings and shaders stay in that folder. The launcher looks for updates,
checks their signature and fetches only the parts that changed.

The same source and program are kept on [Radicle](https://radicle.xyz) too, for when the page above cannot be reached; the
launcher then takes its updates from there. The program is the project `rad:zzbj1A2SA56Gua1K7xVoMCgMi53D`:

```sh
git clone --depth 1 https://seed.radicle.garden/zzbj1A2SA56Gua1K7xVoMCgMi53D.git WingVIn-Download
```

Everything is set in the launcher and in the title's own pause menu, by pad or by mouse and keyboard.
[KEYBINDS.txt](KEYBINDS.txt) has the keys.

## Build

```powershell
.\build-windows.ps1
```

The script says what it needs. [patches/windows](patches/windows/README.md) has the graphics driver. On Linux,
`./install.sh` works as PengVIn's does.

[docs/WINGVIN.md](docs/WINGVIN.md) lists what differs from PengVIn and what comes from other projects.

## Credits

- 2SHY
- AnitaNothahit
- Arisechikun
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
- ę
- eryk (larp)
- Exo
- FLOPPY
- Florens
- Freaknd
- Fufunatorious
- Game0ver
- goldfishdev
- Hellbound
- HeroOfOlympus
- Hufflez
- igotinfected
- J5stln (ReVISE)
- Keldix
- Kroete
- ligmaballs
- lobomfz
- LOCKhart
- luke was here :)
- Noranumi
- owlw
- P@bc
- post
- Raptorbk45
- Rollins
- sandhu-s
- Semog
- SenNerd
- Smimo
- tav5c
- umceko
- v.v
- Valak
- VC12
- volcie
- zocram
- k7Ysh5A41 (first Windows port of PengVIn)
