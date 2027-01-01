"""Catalog gate and portable JavaScript proofs for test-workflows.py."""


def verify(api, launch, cli, revision):
    listing = api("list")
    contract = listing["trailApi"]
    assert contract["version"] == 2 and contract["sourceBytes"] == 32768
    assert set(contract["outputs"]) == {"json", "audit", "assessment", "investigation", "change", "delivery"}
    assert cli("list")["definitions"] == listing["definitions"]
    presets, examples = listing["definitions"], listing["templates"]
    # Each entry also has a paired fixture in test-flock-review, test-research,
    # test-flock-feature or test-flock-epic. A new definition needs that proof.
    assert {k: v["manifest"]["output"] for k, v in presets.items()} == {
        "quick": "audit", "full": "assessment", "research": "investigation", "engineering": "investigation",
        "feature": "change", "epic": "delivery"}
    assert set(examples) == {"Investigate", "Perspectives"}
    for key, definition in {**presets, **examples}.items():
        name = "Copy-" + key
        result = api("save", revision=revision, create=True, name=name, **definition)
        assert "config" in result, result
        revision = result["config"]["revision"]
        assert result["config"]["programs"][name] == dict(definition, decisions=False, version=1)
        if key in {"feature", "epic"}:
            assert "error" in api("preview", program=name, profile="Work", target="input", input={})
        if key in examples or key in {"quick", "full"}:
            args = dict(target="sample/project#7", profile="Work")
            copied = cli("wait", id=launch(name, program=name, **args))
            assert copied["state"] == "complete", copied
            original = dict(program=key) if key in presets else dict(program="adhoc", **definition)
            source = cli("wait", id=launch(name+"-source", **original, **args))
            for field in ["definition", "routes", "planned", "report", "expected_calls"]:
                assert source.get(field) == copied.get(field), field
    quick = presets["quick"]
    # A one-off comparison keeps the declared definition, changes only the
    # profile and requests fresh approval against the original evidence.
    adhoc = dict(quick, program="adhoc", target="sample/project#7", profile="Work")
    first = cli("wait", id=launch("one-off-review", **adhoc))
    assert first["state"] == "complete"
    request = dict(adhoc, profile="Personal", evaluate=first["id"])
    preview = api("preview", **request)
    assert preview["definition"] == first["definition"] and preview["routes"] != first["routes"]
    assert preview["pin"]["digest"] == first["snapshot"]["digest"]
    assert "error" in api("preview", **dict(request, source="return {};"))
    print("PASS one-off review comparison retains the approved definition and frozen evidence")
    draft = api("preview", program="Copy-quick")
    assert "error" in api("start", **dict(draft, program="quick", key="wrong-name"))
    edited = dict(quick, source='ctx.phase("Independent");ctx.artifact("marker",1);'+quick["source"])
    revision = api("save", name="Copy-quick", revision=revision, **edited)["config"]["revision"]
    assert "error" in api("start", **dict(draft, key="old-source"))
    changed = cli("wait", id=launch("edited-quick", program="Copy-quick"))
    assert changed["artifacts"]["marker"] == 1 and changed["definition"] != draft["definition"]
    fabricated = dict(quick, source='return {findings: [], contested: [], missed: []};')
    failed = cli("wait", id=launch("forged-review", program="adhoc", **fabricated))
    assert failed["state"] == "failed" and "No completed review" in failed["error"]
    for bad in [dict(api=3), dict(allow=True), dict(capabilities=["workspace"]), dict(output="unknown")]:
        malformed = dict(quick, manifest=dict(quick["manifest"], **bad))
        assert "error" in api("save", name="Malformed", revision=revision, **malformed)

    job = '{role:"reviewer",task:"Check evidence"}'
    request = dict(program="adhoc", target="input", input={"topic": "sample"},
                   roles=["reviewer"], profile="Work",
                   manifest=dict(api=2, output="json", capabilities=["overlap"]))
    source = f'const j={job};const a=ctx.overlap(j,j);ctx.agent("reviewer","Check gaps",a);return ctx.join();'
    run = cli("wait", id=launch("split", source=source, **request))
    assert run["state"] == "complete" and run["steps"][2]["dependsOn"] == ["step-0"], run
    for key, code, caps in [
        ("forged-pair", f'return exchange(JSON.stringify({{overlap:[{job},{job}]}}));', []),
        ("bad-deps", f'return ctx.overlap({job},{job},[[1],[]]);', ["overlap"]),
        ("no-join", f'return ctx.overlap({job},{job});', ["overlap"]),
        ("double-join", source.replace("return ctx.join()", "ctx.join();return ctx.join()"), ["overlap"]),
    ]:
        args = dict(request, source=code, manifest=dict(request["manifest"], capabilities=caps))
        failed = cli("wait", id=launch(key, **args))
        assert failed["state"] == ("incomplete" if failed["steps"] else "failed") and "error" in failed, failed
        if key in ("forged-pair", "bad-deps"):
            assert not failed["steps"]
    print("PASS catalog copies, edited audit, receipts, capabilities and independent overlap")
    return revision
