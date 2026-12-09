struct Resource { virtual ~Resource() = default; virtual bool ready() const = 0; };
class File final : public Resource {
    bool open_ = false;
public:
    bool ready() const override { return open_; }
    void open() { open_ = true; }
};
