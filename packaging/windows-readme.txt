WingVIn
=======

PengVIn for Windows. It plays your own dump of the title; nothing of the title comes with it.


You need
--------
- Windows 10 22H2 or Windows 11 (64-bit), a processor with AVX2, 32 GB of memory.
- An AMD card: RX 6000, 7000 or 9000 series, with a current Adrenalin driver.
- Resizable BAR (AMD calls it Smart Access Memory) switched on in the BIOS.
- About 10 GB of free disk space beside the title, for its shaders.

Played on an RX 7800 XT and an RX 9070 XT. The RX 6000 series has not been tried on Windows yet.
NVIDIA and Intel cards, HDR screens and PlayStation or Nintendo controllers have not been tried on Windows.


Start
-----
1. Unpack the whole folder to a place you can write to, on a fast SSD. Not under "Program Files".
2. Start WingVIn.exe. Windows may warn about an unknown publisher: More info, Run anyway.
3. Choose the folder of your dump.
4. Press Play. The first start prepares all shaders (about 4 minutes on a Ryzen 7 5800X3D); later starts use them again.

On an AMD card WingVIn tries its own graphics driver once, in a process of its own. If that does not work on your PC,
the title is not started and WingVIn says why. Nothing is installed into Windows, and no administrator is needed.


Settings
--------
Everything is in the launcher and in the title's own pause menu, by pad, keyboard or mouse. Keys can be changed there
too; KEYBINDS.txt lists them. Upscalers, frame generation and Ray Regeneration are installed under
Graphics Components.

On a Radeon RX 9000: Settings > Graphics > Frame generation > FSR, then the multiplier (2x to 5x).

Mods are switched on the launcher's Mods page. The built-in ones are ready to use, in the folder mods beside
WingVIn.exe: put your own in there too, or drop them on the page. Spotify Radio plays from the Spotify app of this
PC: keep it running, then pick its station in the radio wheel. J and L skip while the wheel is open.

Updates: the launcher looks for them itself and asks first (Settings > Updates). Settings, saves and shaders are kept.

Benchmark: Benchmarks > Start Rush hour in the launcher, or F6 on the start screen. It flies from your last story
autosave, so play until the first one. The result shows at the end and stays in the list.

Settings, saves and shaders stay in this folder. To move WingVIn, move the folder. To remove it, delete the folder;
keep "saves" if you want to play on.


If something is wrong
---------------------
- Slow in the first minutes: Windows Defender reads the new files. It passes.
- Turn off limits for the frame rate and overlays in Adrenalin if frames come unevenly.
- The folder "logs" says what happened in the last session.


WingVIn is free software (GPL-3.0-or-later, LICENSE.txt). CREDITS.txt names the projects it is made from, PengVIn first.
