// parakeet.cpp's C API keeps the number of compute threads to itself: 8, unless its
// own command line says otherwise. This sets it, before the first model is loaded.
namespace pk {
void set_num_threads(int n);
}

extern "C" void unimatrix_parakeet_set_threads(int n) { pk::set_num_threads(n); }
