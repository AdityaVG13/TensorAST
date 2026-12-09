typedef int (*Predicate)(const void *value, void *context);
static inline int accept(Predicate test, const void *value, void *context) {
    return test ? test(value, context) : 1;
}
int compare_ints(const void *left, const void *right) {
    return *(const int *)left - *(const int *)right;
}
