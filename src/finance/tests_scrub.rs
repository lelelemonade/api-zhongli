#[cfg(test)]
mod scrub_tests {
    use super::{subscription_display_name, subscription_group_key};

    #[test]
    fn urban_sports_tails_merge() {
        let a = "Urban Sports Club //Berlin/D E/0 2026-07-01T17:18";
        let b = "Urban Sports Club //Berlin/D E/0 2026-06-01T13:53";
        assert_eq!(subscription_group_key(a), subscription_group_key(b));
        assert_eq!(subscription_display_name(a), "Urban Sports Club");
        assert_eq!(subscription_display_name(b), "Urban Sports Club");
    }

    #[test]
    fn abo_contract_ids_still_merge() {
        let a = "DB Vertrieb GmbH Abo 465123";
        let b = "DB Vertrieb GmbH Abo 670999";
        assert_eq!(subscription_group_key(a), subscription_group_key(b));
        assert_eq!(subscription_display_name(a), "DB Vertrieb GmbH");
    }
}
