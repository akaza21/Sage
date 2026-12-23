use sage_core::profile_dir::profile_dir_from_env;

#[test]
fn a_relative_profile_setting_names_a_folder_under_the_current_one() {
    // SAFETY: this is the only test in this binary, and no other thread reads the environment.
    unsafe { std::env::set_var("SAGE_PROFILE_DIR", "scratch") };
    let expected = std::env::current_dir().unwrap().join("scratch");
    assert_eq!(profile_dir_from_env().unwrap(), Some(expected));
}
