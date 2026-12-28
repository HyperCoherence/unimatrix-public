// The desktop App. Phones start the same code from `run` in lib.rs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    unimatrix_app_lib::run();
}
