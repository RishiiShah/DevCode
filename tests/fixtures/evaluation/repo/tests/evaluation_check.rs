#[path = "../src/checkout.rs"]
mod checkout;
#[path = "../src/payment.rs"]
mod payment;

#[test]
fn calculates_total_with_ten_percent_tax() {
    assert_eq!(checkout::calculate_total(100), 110);
}

#[test]
fn tax_uses_ten_percent_rate() {
    assert_eq!(payment::tax(100), 10);
}
