// DLSSNR-AMD's program that makes the weights with four bits, as a library setup calls: no second program in the folder.
#define main nr_int4_weights_main
#include "nr_int4_weights.cpp"
#undef main
extern "C" __declspec(dllexport) int pengvin_dlssnr_int4_v1(int count, char** words) { return nr_int4_weights_main(count, words); }
