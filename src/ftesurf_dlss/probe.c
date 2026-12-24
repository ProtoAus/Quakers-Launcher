/* Check only the adapter we just compiled, in a separate process. No device or NGX startup. */
#ifdef _WIN32
#include <windows.h>
#else
#include <dlfcn.h>
#endif

struct fte_ngx_api;
typedef const struct fte_ngx_api *(*get_api_fn)(unsigned);
int main(int argc, char **argv)
{
    (void)argv;
#ifdef _WIN32
    wchar_t path[32768];
    DWORD length = GetFullPathNameW(L"fte-ngx-sr.dll", 32768, path, NULL);
    if (!length || length >= 32768) return 1;
    HMODULE module = LoadLibraryExW(path, NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    get_api_fn api = module ? (get_api_fn)(void *)GetProcAddress(module, "FTE_NGX_GetAPI") : NULL;
#else
    void *module = dlopen("./fte-ngx-sr.so", RTLD_NOW | RTLD_LOCAL);
    get_api_fn api = module ? (get_api_fn)dlsym(module, "FTE_NGX_GetAPI") : 0;
#endif
    if (!api || !api(2) || api(0) || api(3) || (!!api(4) != (argc == 2)))
        return 1;
    return 0;
}
