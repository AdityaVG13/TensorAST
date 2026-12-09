#include <stdio.h>
int write_status(const char *path) {
    FILE *file = fopen(path, "w");
    if (!file) goto failed;
    fputs("ready", file);
    fclose(file);
    return 0;
failed:
    return -1;
}
