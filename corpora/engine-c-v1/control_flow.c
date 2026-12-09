int classify(int value) {
    switch (value) {
    case 0: return 0;
    case 1: case 2: return 1;
    default: break;
    }
    while (value > 10) value /= 2;
    do { --value; } while (value > 5);
    return value < 0 ? -1 : value;
}
