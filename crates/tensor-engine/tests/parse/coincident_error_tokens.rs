use super::assert_caller_recovery;
use tensor_json::{Value, json};

fn rows(repeat: bool, tail: Option<Value>) -> String {
    let field = json!({"type":"PATTERN","value":"[^,;.|\\n\\r]+"});
    let mut row = vec![
        json!({"type":"SYMBOL","name":"first"}),
        json!({"type":"SEQ","members":[
            {"type":"SYMBOL","name":"first"},
            {"type":"STRING","value":","},
            {"type":"SYMBOL","name":"second"}
        ]}),
    ];
    if let Some(tail) = tail {
        row.push(json!({"type":"SEQ","members":[{"type":"STRING","value":"."}, tail]}));
    }
    let doc = if repeat {
        json!({"type":"REPEAT","content":{"type":"SYMBOL","name":"row"}})
    } else {
        json!({"type":"SYMBOL","name":"row"})
    };
    json!({
        "name":"probe",
        "rules":{
            "doc":doc,
            "row":{"type":"CHOICE","members":row},
            "first":field,
            "second":field
        },
        "extras":[{"type":"PATTERN","value":"\\s"}]
    })
    .to_string()
}

#[test]
fn a_field_sharing_a_state_with_every_conflict_free_literal_stays_in_error_mode() {
    assert_caller_recovery(
        &rows(true, None),
        &[
            (
                "a,,b\n",
                "239c66dceecf1e1be1b2515aa23b9f328656e18dccee05d4a1142ff47c02baa3",
            ),
            (
                "a b,,c\n",
                "e0fa10898466226c2d65ba7773be660c1cbba5c73ea2ae29d8b25939aa1f2727",
            ),
            (
                "x,,y\nz\n",
                "81af9330d51048a16b80fa888396f3f0dc5c5522fb3a6ca312df38046d984c9b",
            ),
        ],
    );
}

#[test]
fn a_field_never_sharing_a_state_with_a_conflict_free_literal_leaves_error_mode() {
    assert_caller_recovery(
        &rows(false, None),
        &[
            (
                "a,,b\n",
                "c076d32ca607853493f4670f05e80e1ab9e9308da826b10d30a5d50708813e6a",
            ),
            (
                "a b,,c\n",
                "4017f653fb0ffb34494be52364f9501a703aebe2582c1dc21ca3b13b3c4de334",
            ),
            (
                "x,,y\nz\n",
                "9bca4478ccb76b12ba904ee5e99ecbcd33a3fe5e1c5d0234a33d018ca5a30051",
            ),
        ],
    );
}

#[test]
fn an_immediate_literal_outside_the_field_states_keeps_the_field_in_error_mode() {
    assert_caller_recovery(
        &rows(
            true,
            Some(json!({"type":"IMMEDIATE_TOKEN","content":{"type":"STRING","value":";"}})),
        ),
        &[
            (
                "a,,b\n",
                "239c66dceecf1e1be1b2515aa23b9f328656e18dccee05d4a1142ff47c02baa3",
            ),
            (
                ".;a,,b\n",
                "64dbc7adb6d425827fbfb4fbfe99b58b35a95b338e6ec08bae12f08f95785953",
            ),
        ],
    );
}

#[test]
fn a_separated_literal_outside_the_field_states_evicts_the_field_from_error_mode() {
    assert_caller_recovery(
        &rows(true, Some(json!({"type":"STRING","value":";"}))),
        &[
            (
                "a,,b\n",
                "c076d32ca607853493f4670f05e80e1ab9e9308da826b10d30a5d50708813e6a",
            ),
            (
                "x,,y\nz\n",
                "b9866d177ee7a5b204f7422e8c464d002db8a2b4f0f5f6a8a686a46fb06c8bd4",
            ),
            (
                ".;a,,b\n",
                "33a884a1a3c367e3c87644e8e9d0a67615cab76d53f72d310a408522ad67afa6",
            ),
        ],
    );
}
