#ifndef EDITOR_CONFIG_H
#define EDITOR_CONFIG_H
#define MAX_ITEMS 64
typedef struct { unsigned flags; const char *name; } Config;
extern Config default_config;
int load_config(const char *path, Config *out);
#endif
