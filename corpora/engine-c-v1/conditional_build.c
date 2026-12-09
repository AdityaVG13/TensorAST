#define FEATURE_CACHE 1
#if defined(FEATURE_CACHE) && FEATURE_CACHE
static unsigned hits = 0;
void record_hit(void) { ++hits; }
#else
void record_hit(void) {}
#endif
