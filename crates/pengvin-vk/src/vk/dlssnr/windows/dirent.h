// DLSSNR-AMD looks for the card's sensors in Linux's /sys with these; there is none on Windows, so nothing is ever found.
#pragma once
struct dirent { const char* d_name; };
struct DIR {};
inline DIR* opendir(const char*) { return nullptr; }
inline dirent* readdir(DIR*) { return nullptr; }
inline int closedir(DIR*) { return 0; }
