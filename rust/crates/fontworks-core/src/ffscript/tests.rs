use super::*;

#[test]
fn the_language_runs() {
    let mut s = Session::default();
    let v = s
        .run(
            r#"
            # loops, arrays, strings and functions
            total = 0
            i = 1
            while (i <= 10)
                if (i % 2 == 0)
                    total += i
                elseif (i == 5)
                    total += 100
                else
                    total = total + 0
                endif
                i++
            endloop
            a = [1, 2.5, "x"]
            a[0] = 7
            Print("total", total, a[0], SizeOf(a), Strsub("fontforge", 4), ToUpper("ab"), 0x10, 010, 0u41)
            return total
            "#,
            vec![Value::Str("t.pe".into())],
        )
        .unwrap();
    assert_eq!(v, Value::Int(130));
    assert_eq!(s.output, "total 130 7 3 forge AB 16 8 0u41\n");
    assert!(s.run("x = 1 +", vec![]).is_err());
    assert!(s.run("Nope()", vec![]).unwrap_err().contains("not a FontForge function"));
}

#[test]
fn a_batch_script_converts_and_edits_a_font() {
    let dir = std::env::temp_dir().join(format!("fontworks-test-{}-pe", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("convert.pe");
    std::fs::write(
        &script,
        r#"
        Open($1)
        SelectAll()
        RemoveOverlap()
        Select("a")
        SetWidth(600)
        foreach
          Print(GlyphInfo("Name"), GlyphInfo("Width"))
        endloop
        SetFontNames("TestPS", "Test Family")
        Select("A", "V")
        Generate($2)
        Save($3)
        Print($fontname, CharCnt() > 50)
        "#,
    )
    .unwrap();
    let args = [concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/Ambrosia.sfd").to_string(), dir.join("out.ttf").to_string_lossy().into_owned(), dir.join("out.sfd").to_string_lossy().into_owned()];
    let s = run_file(&script, &args).unwrap();
    assert_eq!(s.output, "a 600\nTestPS 1\n");
    let ttf = crate::open(dir.join("out.ttf")).unwrap();
    assert_eq!((ttf.glyph("a").unwrap().advance, ttf.info.family.as_str()), (600.0, "Test Family"));
    assert_eq!(crate::open(dir.join("out.sfd")).unwrap().info.postscript_name, "TestPS");
    let _ = std::fs::remove_dir_all(&dir);
}
