use temps::report::summary;

#[test]
fn a_mean_mixes_units() {
    assert_eq!(
        summary(&["20C", "68F"]).unwrap(),
        "mean 20.0C over 2 readings"
    );
}

#[test]
fn no_readings_is_an_error() {
    assert!(summary(&[]).is_err());
}
