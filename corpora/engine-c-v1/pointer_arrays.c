static const char *names[] = { "alpha", "beta", "gamma" };
const char *find_name(unsigned index) {
    const unsigned count = sizeof names / sizeof names[0];
    return index < count ? names[index] : (const char *)0;
}
