use super::*;

#[test]
fn string_key_prototype_lookup_preserves_observable_behavior() {
    let script = r#"
        function read(o, k, n) {
            let v;
            for (let i = 0; i < n; i++) v = o[k];
            return v;
        }
        const parent = { inherited: 11 };
        const child = Object.create(parent);
        const keyHolder = { missing: 1 }; // Keep the absent name interned.
        if (read(child, 'inherited', 1200) !== 11) throw Error('prototype data');
        if (read(child, 'missing', 1200) !== undefined) throw Error('absent');
        Object.prototype.missing = 47;
        if (read(child, 'missing', 1200) !== 47) throw Error('Object.prototype added');
        Object.prototype.missing = 49;
        if (read(child, 'missing', 1200) !== 49) throw Error('Object.prototype changed');
        delete Object.prototype.missing;
        if (read(child, 'missing', 1200) !== undefined) throw Error('Object.prototype deleted');
        if (read(child, '__proto__', 1200) !== parent) throw Error('__proto__ getter receiver');
        parent.inherited = 13;
        if (read(child, 'inherited', 1200) !== 13) throw Error('prototype mutation');
        child.inherited = undefined;
        if (read(child, 'inherited', 1200) !== undefined) throw Error('undefined shadow');
        delete child.inherited;
        Object.setPrototypeOf(child, { inherited: 17 });
        if (read(child, 'inherited', 1200) !== 17) throw Error('prototype replacement');

        let calls = 0;
        const getterParent = { get inherited() { calls++; return 19; } };
        Object.setPrototypeOf(child, getterParent);
        if (read(child, 'inherited', 1200) !== 19 || calls !== 1200)
            throw Error('prototype getter');
        let traps = 0;
        const proxy = new Proxy({}, { get(t, k) { traps++; return 23; } });
        Object.setPrototypeOf(child, proxy);
        if (read(child, 'inherited', 1200) !== 23 || traps !== 1200)
            throw Error('prototype proxy');

        const indexedParent = { 0: 29, 4294967294: 31, '01': 37, 4294967295: 41 };
        const indexed = Object.create(indexedParent);
        if (read(indexed, '0', 1200) !== 29 ||
            read(indexed, '4294967294', 1200) !== 31 ||
            read(indexed, '01', 1200) !== 37 ||
            read(indexed, '4294967295', 1200) !== 41) throw Error('index keys');
        const map = { keep: 43, remove: 1, other: 2 };
        delete map.remove;
        if (read(map, 'keep', 1200) !== 43) throw Error('map own');
        if (read(map, 'missing', 1200) !== undefined) throw Error('map absent');
    "#;
    run(script, false, false);
    run(script, true, false);
    for tier in [None, Some(JitReadTier::StringOwn)] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_profitability_trials(false)
                .jit_stats(true)
                .jit_read_tier(tier),
            |mut cx| {
                eval_checked(cx, script);
                let stats = cx.vm().jit_backoff_stats();
                assert!(stats.native_string_lookup_absent_hits > 0, "{stats:?}");
                assert!(stats.native_string_lookup_proto_hits > 0, "{stats:?}");
                assert!(stats.native_string_lookup_map_own_hits > 0, "{stats:?}");
                Heap::run_gc(cx, GcType::Normal);
                eval_checked(
                    cx,
                    r#"
                if (read(indexed, '0', 1200) !== 29) throw Error('post-GC index');
                if (read(map, 'keep', 1200) !== 43) throw Error('post-GC map');
                const afterGcParent = { inherited: 59 };
                const afterGcChild = Object.create(afterGcParent);
                if (read(afterGcChild, 'inherited', 1200) !== 59) throw Error('post-GC prototype');
            "#,
                );
                let after_gc = cx.vm().jit_backoff_stats();
                assert!(
                    after_gc.native_string_lookup_map_own_hits
                        > stats.native_string_lookup_map_own_hits,
                    "{after_gc:?}"
                );
                assert!(
                    after_gc.native_string_lookup_proto_hits
                        > stats.native_string_lookup_proto_hits,
                    "{after_gc:?}"
                );
            },
        );
    }
}
