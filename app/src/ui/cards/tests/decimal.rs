//! Decimal slider values must remain on the server's step grid.

use super::*;

#[test]
fn a_decimal_slider_step_submits_the_exact_grid_value() {
    let fake = Arc::new(Fake::console());
    let mut card = every_field();
    card["fields"] = json!([{"key": "hours", "type": "number", "label": "Hours", "min": 0, "max": 1, "step": 0.1}]);
    card["values"] = json!({"hours": 0});
    serve(&fake, 10, with_card(card));
    let mut rt = opened(&fake, TALL, 10);
    let [x, y, w, h] = rect(&rt, "field-18-hours");
    rt.pointer_down(x + w * 0.1, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x + w * 0.1, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    click(&mut rt, "button-18-go");
    let requests = sent(&fake, "/api/questions/18/answer");
    assert_eq!(requests[0]["values"]["hours"], json!(0.1));
}
