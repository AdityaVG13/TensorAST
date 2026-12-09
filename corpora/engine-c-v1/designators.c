struct Address { const char *host; int port; };
static const struct Address endpoints[] = {
    [0] = { .host = "localhost", .port = 8080 },
    [2] = { "backup", 8081 },
};
int port_at(unsigned i) { return endpoints[i].port; }
