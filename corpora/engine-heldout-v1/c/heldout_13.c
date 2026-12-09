
__cdecl void mymethod(){
    return;
}

__fastcall void mymethod(){
    return;
}

void __stdcall f() { }

void (__stdcall g)() { }

void __stdcall h();

void (__stdcall j());

typedef void(__stdcall *fp)();

