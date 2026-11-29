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
    // FontForge's bPrint writes the values with no separator.
    assert_eq!(s.output, "total13073forgeAB1680u0041\n");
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
    assert_eq!(s.output, "a600\nTestPS1\n");
    let ttf = crate::open(dir.join("out.ttf")).unwrap();
    assert_eq!((ttf.glyph("a").unwrap().advance, ttf.info.family.as_str()), (600.0, "Test Family"));
    assert_eq!(crate::open(dir.join("out.sfd")).unwrap().info.postscript_name, "TestPS");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lookups_os2_values_and_preserved_tables_reach_the_output() {
    let dir = std::env::temp_dir().join(format!("fontworks-test-{}-pe2", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("t.bin"), b"data").unwrap();
    let script = dir.join("lookups.pe");
    std::fs::write(
        &script,
        r#"
        Open($1)
        AddLookup("smcp", "gsub_single", 0, [["smcp", [["latn", ["dflt"]]]]])
        AddLookupSubtable("smcp", "smcp-1")
        Select("a")
        AddPosSub("smcp-1", "A")
        Print(GetPosSub("*")[0][1], GetLookupInfo("smcp")[0], GetLookupOfSubtable("smcp-1"))
        SetOS2Value("VendorID", "FWRK")
        SetOS2Value("SubXSize", 610)
        Print(GetOS2Value("VendorID"), GetOS2Value("SubXSize"))
        SetGasp(65535, 15)
        SetMaxpValue("StorageCnt", 7)
        LoadTableFromFile("TEST", $3)
        SelectAll()
        AddInflections()
        Harmonize()
        RoundToCluster()
        Generate($2)
        AddATT("x")
        "#,
    )
    .unwrap();
    let args = [concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/Ambrosia.sfd").to_string(), dir.join("out.ttf").to_string_lossy().into_owned(), dir.join("t.bin").to_string_lossy().into_owned()];
    let e = run_file(&script, &args).err().expect("AddATT fails");
    assert!(e.contains("no longer works"), "{e}");
    let data = std::fs::read(dir.join("out.ttf")).unwrap();
    let info = crate::fontinfo::from_binary(&data);
    assert_eq!(info.get("openTypeOS2VendorID").and_then(|v| v.as_string()), Some("FWRK"));
    assert_eq!(info.get("openTypeOS2SubscriptXSize").and_then(|v| v.as_signed_integer()), Some(610));
    assert_eq!(info.get("openTypeGaspRangeRecords").and_then(|v| v.as_array()).map(|a| a.len()), Some(1));
    let f = read_fonts::FontRef::new(&data).unwrap();
    use read_fonts::TableProvider;
    assert_eq!(f.data_for_tag(read_fonts::types::Tag::new(b"TEST")).map(|d| d.as_bytes().to_vec()), Some(b"data".to_vec()));
    assert!(f.gsub().is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn names_comments_and_outline_builtins_work() {
    let mut s = Session::default();
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/Ambrosia.sfd");
    s.run(
        r#"
        Open($1)
        SetTTFName(0x409, 7, "Mark")
        SetTTFName(0x40c, 1, "Famille")
        Print(GetTTFName(0x409, 7), GetTTFName(0x40c, 1), GetTTFName(0x409, 1))
        Select("a")
        SetGlyphComment("note")
        SetGlyphClass("mark")
        SetUnicodeValue(0x61)
        "#,
        vec![Value::Str("t.pe".into()), Value::Str(font.into())],
    )
    .unwrap();
    assert_eq!(s.output, "MarkFamilleAmbrosia\n");
    let open = s.font().unwrap();
    let a = open.font.index_of("a").unwrap();
    assert_eq!(open.font.glyphs[a].lib.get(&format!("{}comment", crate::ufo::ATTR_PREFIX)).and_then(|v| v.as_string()), Some("note"));
    // Two encodings: the extra one becomes a referring glyph.
    open.font.glyphs[a].unicodes.push('\u{E001}');
    open.font.reindex();
    // Two open halves of a square join into one closed contour.
    let p = |x: f64, y: f64, typ| crate::outline::Point { x, y, typ, smooth: false };
    use crate::outline::PointType::*;
    open.font.glyphs[a].contours = vec![
        crate::outline::Contour { points: vec![p(0.0, 0.0, Move), p(0.0, 100.0, Line), p(100.0, 100.0, Line)] },
        crate::outline::Contour { points: vec![p(100.0, 100.0, Move), p(100.0, 0.0, Line), p(0.0, 0.0, Line)] },
    ];
    s.run("Select(\"a\")\nMultipleEncodingsToReferences()\nJoin()", vec![]).unwrap();
    let open = s.font().unwrap();
    let a = open.font.index_of("a").unwrap();
    assert_eq!(open.font.glyphs[a].contours.len(), 1);
    assert!(open.font.glyphs[a].contours[0].is_closed() && open.font.glyphs[a].contours[0].points.len() == 4);
    let e = open.font.index_of_char('\u{E001}').map(|i| &open.font.glyphs[i]).unwrap();
    assert_eq!(e.components[0].base, "a");
}

#[test]
fn multiple_master_builtins_switch_and_reblend() {
    let mut s = Session::default();
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/CaslonMM.sfd");
    s.run(
        r#"
        Open($1)
        names = MMAxisNames()
        b = MMAxisBounds(0)
        Print(SizeOf(MMInstanceNames()), names[0], b[0] < b[2])
        MMChangeInstance(0)
        Select("a")
        w0 = GlyphInfo("Width")
        SetWidth(w0 + 1)
        MMChangeInstance(-1)
        MMChangeInstance(0)
        Select("a")
        Print(GlyphInfo("Width") == w0 + 1)
        MMChangeInstance(-1)
        "#,
        vec![Value::Str("t.pe".into()), Value::Str(font.into())],
    )
    .unwrap();
    let lines: Vec<&str> = s.output.lines().collect();
    assert!(lines[0].ends_with("1") && lines[1] == "1", "{}", s.output);
    let mm = s.font().unwrap().font.mm.clone().unwrap();
    let lo: Vec<i64> = (0..mm.family.axes.len()).map(|a| (mm.axis_bounds(a).0 * 65536.0) as i64).collect();
    let arr = lo.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(", ");
    s.run(&format!("MMChangeWeight([{arr}])\nMMBlendToNewFont([{arr}])"), vec![]).unwrap();
    let a = mm.masters[0].index_of("a").unwrap();
    assert_eq!(s.font().unwrap().font.glyphs[a].advance, mm.masters[0].glyphs[a].advance);
}

#[test]
fn balance_leaves_fontforges_nan_handles_and_generate_refuses_them() {
    // FontForge's SplineBalance divides by zero on bar's mirrored cap
    // handles: its own SFD output has "nan nan nan nan 58 714 c".
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fonts/Ambrosia.sfd");
    let out = std::env::temp_dir().join(format!("fontworks-test-{}-nan.ttf", std::process::id()));
    let mut s = Session::default();
    let e = s.run("Open($1)\nSelectAll()\nBalance()\nGenerate($2)", vec![Value::Str("t.pe".into()), Value::Str(font.into()), Value::Str(out.to_string_lossy().into_owned())]).unwrap_err();
    assert!(e.contains("NaN value in spline creation"), "{e}");
    let f = &s.font().unwrap().font;
    let bar = &f.glyphs[f.index_of("bar").unwrap()].contours[0].points;
    assert!(bar[1].x.is_nan() && bar[2].y.is_nan() && bar[3].x == 58.0);
}
