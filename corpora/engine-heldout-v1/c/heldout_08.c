
int main() {
    int arg;
    __try {
        __try {
            arg = 1;
            __leave;
        } __except (-1) {
            arg = 2;
        }
        __leave;
        arg = 3;
    } __finally {
        printf("arg: %d\n", arg);
    }
}

