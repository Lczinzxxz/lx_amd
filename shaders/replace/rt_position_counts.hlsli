// Counts diagnostic position and facing tests once per active wave.
#ifdef LARP_RT_COUNTS
RWByteAddressBuffer rt_counts : register(u252, space1);
void rt_count(uint counter, bool lanes)
{
    uint count = WaveActiveCountBits(lanes);
    if (WaveIsFirstLane() && count != 0u)
    {
        uint previous;
        rt_counts.InterlockedAdd(34000u + 4u * counter, count, previous);
    }
}
#else
#define rt_count(counter, lanes)
#endif
