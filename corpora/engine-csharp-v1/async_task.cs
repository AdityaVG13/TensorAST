using System.Threading.Tasks;
public sealed class Loader {
    public async Task<int> CountAsync() {
        await Task.Yield();
        return 1;
    }
}
