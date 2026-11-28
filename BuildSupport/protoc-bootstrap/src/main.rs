fn main() {
    println!("{}", protoc_bin_vendored::protoc_bin_path().unwrap().display());
    println!("{}", protoc_bin_vendored::include_path().unwrap().display());
}
