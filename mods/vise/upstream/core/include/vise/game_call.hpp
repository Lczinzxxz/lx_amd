#pragma once

// PengVIn port: the calling convention of the game's own functions. The game is
// a Windows program, so a native Linux build has to say so on every pointer to
// one; a plain pointer would pass the arguments in the wrong registers.

#ifndef VISE_GAME_CALL
#  if defined(__linux__) && defined(__x86_64__)
#    define VISE_GAME_CALL __attribute__((ms_abi))
#  else
#    define VISE_GAME_CALL
#  endif
#endif
