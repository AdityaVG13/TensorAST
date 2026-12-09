enum Mode { MODE_READ = 1, MODE_WRITE = 2 };
union Value { long integer; double real; };
struct Record {
    unsigned active : 1;
    unsigned mode : 3;
    union Value value;
};
void activate(struct Record *r) { r->active = 1; r->mode = MODE_READ; }
