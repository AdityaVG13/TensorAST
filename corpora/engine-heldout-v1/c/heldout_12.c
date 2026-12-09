
int main() {
  int var;
  __asm__(
    "nop;"
    : [var] "=r"(var)
    :
    : "eax", "ra" "x"
  );

  asm("addq %2,%0; adcq %3,%1"
      : "+m"(rp[0]), "+d"(high)
      : "r"(c1), "g"(0)
      : "cc"
  );
}


