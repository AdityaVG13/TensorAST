using Callback = void (*)(unsigned, void *);
class Events {
    Callback callback_ = nullptr;
    void *context_ = nullptr;
public:
    void bind(Callback callback, void *context) { callback_ = callback; context_ = context; }
    void emit(unsigned event) { if (callback_) callback_(event, context_); }
};
