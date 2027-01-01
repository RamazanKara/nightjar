"""Verify Android CI workflow caches/concurrency, CargoAndroidBuild cacheability, and unit-test sharding."""

import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

if __package__:
    from .update_test_shard_timings import measure
else:
    from update_test_shard_timings import measure

try:
    import yaml
except ImportError:  # pragma: no cover
    yaml = None


CLIENT_ROOT = Path(__file__).resolve().parent.parent
REPO_ROOT = CLIENT_ROOT.parent
APP_BUILD_GRADLE = CLIENT_ROOT / "app/build.gradle"
TEST_SRC_ROOT = CLIENT_ROOT / "app/src/test/java"
TEST_DEBUG_SRC_ROOT = CLIENT_ROOT / "app/src/testDebug/java"
MIRROR_WORKFLOW = CLIENT_ROOT / ".github/workflows/android.yml"
ROOT_WORKFLOW = REPO_ROOT / ".github/workflows/nightjar-android.yml"

ROBOLECTRIC_TEST_RE = re.compile(
    r"(?m)^\s*(?:@RunWith\s*\(\s*(?:org\.robolectric\.)?(?:Parameterized)?RobolectricTestRunner\.class\s*\)"
    r"|@Config\s*\(|import\s+(?:static\s+)?org\.robolectric\.)"
)
ACTIVITY_LAUNCH_RE = re.compile(r"(Robolectric\.buildActivity|Robolectric\.setupActivity|ActivityScenario)")
COMMENTS_OR_STRINGS_RE = re.compile(
    r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'|//[^\n]*|/\*.*?\*/',
    re.S,
)
PACKAGE_DECL_RE = re.compile(r"(?m)^\s*package\s+([A-Za-z0-9_.]+)\s*;?")
IMPORT_STMT_RE = re.compile(r"(?m)^\s*import\s+(static\s+)?([A-Za-z0-9_.*]+)\s*;?")
IMPLEMENTS_CLASS_RE = re.compile(r"@Implements\b[^{}]*?\bclass\s+([A-Za-z0-9_]+)\b", re.S)
TEST_ANNOTATION_RE = re.compile(r"@Test\b")
CONFIG_ANNOTATION_RE = re.compile(r"@Config\s*\([^)]*\)", re.S)
CONFIG_SDK_ATTR_RE = re.compile(r"\bsdk\s*=\s*(?:\{([^}]+)\}|([^,)\s]+))")
VERSION_CODE_REF_RE = re.compile(r"^(?:android\.os\.)?Build\.VERSION_CODES\.([A-Z0-9_]+)$")
VERSION_CODES = {
    "N": 24,
    "N_MR1": 25,
    "O": 26,
    "O_MR1": 27,
    "P": 28,
    "Q": 29,
    "R": 30,
    "S": 31,
    "S_V2": 32,
    "TIRAMISU": 33,
    "UPSIDE_DOWN_CAKE": 34,
    "VANILLA_ICE_CREAM": 35,
    "BAKLAVA": 36,
}
HEAVY_UI_NAME_RE = re.compile(
    r"(Activity|Game|AppView|PcView|Settings|Overlay|Menu|Shell|Dialog|Navigation|Controller|Recovery)"
)


def strip_comments(text: str) -> str:
    """Mirror TestShardPlanner.stripComments in client/app/build.gradle."""
    return COMMENTS_OR_STRINGS_RE.sub(lambda m: " " if m.group(0).startswith("/") else m.group(0), text)


def _extract_package(stripped: str) -> str:
    match = PACKAGE_DECL_RE.search(stripped)
    return match.group(1) if match else ""


def _extract_shadow_classes(stripped: str) -> set[str]:
    return {m.group(1) for m in IMPLEMENTS_CLASS_RE.finditer(stripped)}


def _references_helper(
    stripped: str,
    caller_pkg: str,
    helper_key: str,
    word_patterns: dict[str, re.Pattern[str]],
) -> bool:
    simple_name = helper_key.rsplit("/", 1)[-1]
    if simple_name not in stripped:
        return False
    pattern = word_patterns.get(simple_name)
    if pattern is None:
        pattern = re.compile(rf"\b{re.escape(simple_name)}\b")
        word_patterns[simple_name] = pattern
    if not pattern.search(stripped):
        return False
    helper_pkg = helper_key.rsplit("/", 1)[0].replace("/", ".") if "/" in helper_key else ""
    helper_fqn = helper_key.replace("/", ".")
    if caller_pkg == helper_pkg or helper_fqn in stripped:
        return True
    for imp in IMPORT_STMT_RE.finditer(stripped):
        target = imp.group(2)
        if target == helper_fqn or target.startswith(helper_fqn + ".") or (helper_pkg and target == helper_pkg + ".*"):
            return True
    return False


def _imports_test_launcher(
    caller_key: str,
    stripped: str,
    test_launchers: set[str],
    shadow_classes_by_test: dict[str, set[str]],
) -> bool:
    for imp in IMPORT_STMT_RE.finditer(stripped):
        is_static = imp.group(1) is not None
        parts = imp.group(2).split(".")
        for i, part in enumerate(parts):
            if not part.endswith("Test"):
                continue
            cls_key = "/".join(parts[: i + 1])
            if cls_key == caller_key or cls_key not in test_launchers:
                continue
            member = parts[i + 1] if i + 1 < len(parts) else ""
            if is_static or (member and member not in shadow_classes_by_test.get(cls_key, set())):
                return True
    return False


def find_indirect_activity_tests(all_source_files: dict[str, Path]) -> set[str]:
    """Mirror TestShardPlanner.findIndirectActivityTests in client/app/build.gradle."""
    if not all_source_files:
        return set()
    stripped: dict[str, str] = {}
    pkgs: dict[str, str] = {}
    activity_helpers: set[str] = set()
    test_launchers: set[str] = set()
    shadow_classes_by_test: dict[str, set[str]] = {}
    for key, path in all_source_files.items():
        clean = strip_comments(path.read_text(encoding="utf-8"))
        stripped[key] = clean
        pkgs[key] = _extract_package(clean)
        if ACTIVITY_LAUNCH_RE.search(clean):
            if key.endswith("Test"):
                test_launchers.add(key)
                shadow_classes_by_test[key] = _extract_shadow_classes(clean)
            else:
                activity_helpers.add(key)

    word_patterns: dict[str, re.Pattern[str]] = {}
    changed = True
    while changed:
        changed = False
        for key, clean in stripped.items():
            if key.endswith("Test") or key in activity_helpers:
                continue
            pkg = pkgs[key]
            if _imports_test_launcher(key, clean, test_launchers, shadow_classes_by_test) or any(
                _references_helper(clean, pkg, helper, word_patterns) for helper in activity_helpers
            ):
                activity_helpers.add(key)
                changed = True

    indirect: set[str] = set()
    for key, clean in stripped.items():
        if not key.endswith("Test") or key in test_launchers:
            continue
        pkg = pkgs[key]
        if _imports_test_launcher(key, clean, test_launchers, shadow_classes_by_test) or any(
            _references_helper(clean, pkg, helper, word_patterns) for helper in activity_helpers
        ):
            indirect.add(key)
    return indirect


def classify_tier(
    text: str,
    rel_path: str | None = None,
    indirect_activity_tests: set[str] | None = None,
) -> str:
    """Mirror TestShardPlanner.classifyTier in client/app/build.gradle."""
    if not ROBOLECTRIC_TEST_RE.search(text):
        return "pure"
    if ACTIVITY_LAUNCH_RE.search(strip_comments(text)):
        return "robo-activity"
    if rel_path is not None and indirect_activity_tests and rel_path in indirect_activity_tests:
        return "robo-activity"
    return "robo-lite"


def extract_config_sdks(text: str) -> set[int]:
    """Mirror TestShardPlanner.extractConfigSdks in client/app/build.gradle."""
    sdks: set[int] = set()
    for cfg in CONFIG_ANNOTATION_RE.finditer(text):
        for attr in CONFIG_SDK_ATTR_RE.finditer(cfg.group(0)):
            raw = attr.group(1) if attr.group(1) is not None else attr.group(2)
            for token in raw.split(","):
                tok = token.strip()
                if not tok:
                    continue
                if tok.isdigit():
                    sdks.add(int(tok))
                else:
                    match = VERSION_CODE_REF_RE.match(tok)
                    if match and match.group(1) in VERSION_CODES:
                        sdks.add(VERSION_CODES[match.group(1)])
    return sdks


def partition_by_tier(
    test_files: dict[str, Path],
    selected: list[str],
    indirect_activity_tests: set[str] | None = None,
) -> dict[str, list[str]]:
    """Mirror TestShardPlanner.partitionByTier in client/app/build.gradle."""
    tiers: dict[str, list[str]] = {"pure": [], "robo-lite": [], "robo-activity": []}
    for rel in selected:
        tiers[classify_tier(test_files[rel].read_text(encoding="utf-8"), rel, indirect_activity_tests)].append(rel)
    for items in tiers.values():
        items.sort()
    return tiers


def load_timing_map(timing_file: Path | None) -> dict[str, int]:
    """Mirror TestShardPlanner.loadTimingMap in client/app/build.gradle."""
    timings: dict[str, int] = {}
    if timing_file is None or not timing_file.is_file():
        return timings
    for raw_line in timing_file.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        sep = line.find("=")
        if sep <= 0:
            continue
        raw_key = re.sub(r"\.(java|kt|class)$", "", line[:sep].strip()).replace(".", "/")
        raw_val = line[sep + 1 :].strip()
        if not raw_key or not raw_val:
            continue
        try:
            parsed = float(raw_val)
        except ValueError:
            continue
        if math.isfinite(parsed) and parsed > 0.0:
            timings[raw_key] = max(1, int(round(parsed)))
    return timings


def estimate_weight(
    rel_path: str,
    file_path: Path,
    timing_map: dict[str, int],
    indirect_activity_tests: set[str] | None = None,
) -> int:
    """Mirror TestShardPlanner.estimateWeight in client/app/build.gradle."""
    timed = timing_map.get(rel_path)
    if timed is not None and timed > 0:
        return timed
    text = file_path.read_text(encoding="utf-8")
    size = file_path.stat().st_size - file_path.read_bytes().count(b"\r")
    test_count = max(1, len(TEST_ANNOTATION_RE.findall(text)))
    tier = classify_tier(text, rel_path, indirect_activity_tests)
    if tier != "pure":
        launches_activity = tier == "robo-activity"
        is_parameterized = "Parameterized" in text
        sdk_mult = 1
        for cfg in CONFIG_ANNOTATION_RE.finditer(text):
            for attr in CONFIG_SDK_ATTR_RE.finditer(cfg.group(0)):
                if attr.group(1) is not None:
                    entries = sum(1 for item in attr.group(1).split(",") if item.strip())
                    if entries > sdk_mult:
                        sdk_mult = entries
        weight = 2200 if launches_activity else 1200
        if is_parameterized:
            weight += 800
        weight += (350 if launches_activity else 180) * test_count * sdk_mult
        weight += (size // 32) * sdk_mult
        if HEAVY_UI_NAME_RE.search(file_path.name):
            weight += 400
        return weight
    weight = 100 + 40 * test_count + (size // 128)
    if "RustBridge" in text or "Native" in file_path.name:
        weight += 250
    return weight


def shard_inputs(
    test_files: dict[str, Path],
    timing_map: dict[str, int],
    indirect_activity_tests: set[str] | None = None,
) -> list[tuple[str, int, set[int]]]:
    """Read each suite's weight and SDKs once per timing mode, independent of the shard count."""
    return [
        (rel, estimate_weight(rel, path, timing_map, indirect_activity_tests),
         extract_config_sdks(path.read_text(encoding="utf-8")))
        for rel, path in test_files.items()
    ]


def plan_shards(entries: list[tuple[str, int, set[int]]], shard_total: int) -> list[list[str]]:
    """Mirror TestShardPlanner.selectShard, keeping all buckets from one pass."""
    sdk_candidates: dict[int, list[tuple[str, int, set[int]]]] = {}
    for entry in entries:
        for sdk in entry[2]:
            sdk_candidates.setdefault(sdk, []).append(entry)
    weighted = sorted(entries, key=lambda item: (-item[1], item[0]))
    loads = [0] * shard_total
    counts = [0] * shard_total
    buckets: list[list[str]] = [[] for _ in range(shard_total)]

    pinned: set[str] = set()
    if shard_total > 1 and sdk_candidates:
        covered: set[int] = set()
        all_sdks = sorted(sdk_candidates)
        while len(covered) < len(all_sdks):
            target_sdk = min(
                (sdk for sdk in all_sdks if sdk not in covered),
                key=lambda sdk: (len(sdk_candidates[sdk]), sdk),
            )
            best_entry = min(
                sdk_candidates[target_sdk],
                key=lambda entry: (
                    -sum(1 for sdk in entry[2] if sdk not in covered),
                    entry[1],
                    entry[0],
                ),
            )
            if best_entry[0] not in pinned:
                pinned.add(best_entry[0])
                buckets[0].append(best_entry[0])
                loads[0] += best_entry[1]
                counts[0] += 1
            covered.update(best_entry[2])

    for rel, weight, _sdks in weighted:
        if rel in pinned:
            continue
        best = min(range(shard_total), key=lambda s: (loads[s], counts[s], s))
        buckets[best].append(rel)
        loads[best] += weight
        counts[best] += 1
    return [sorted(bucket) for bucket in buckets]


def partition_abis(abi_list: list[str], parallelism: int) -> list[list[str]]:
    """Mirror CargoAndroidBuild.partitionAbis in client/app/build.gradle."""
    if not abi_list:
        return []
    group_count = max(1, min(parallelism, len(abi_list)))
    groups: list[list[str]] = [[] for _ in range(group_count)]
    for idx, abi in enumerate(abi_list):
        groups[idx % group_count].append(abi)
    return groups


def _workflow_on(data: dict) -> dict:
    # PyYAML 1.1 parses bare `on:` as boolean True.
    return data.get("on") or data.get(True) or {}


def _find_step(job: dict, step_id: str) -> dict:
    for step in job.get("steps", []):
        if isinstance(step, dict) and step.get("id") == step_id:
            return step
    raise AssertionError(f"step id={step_id!r} not found")


class WorkflowPhase2Tests(unittest.TestCase):
    @unittest.skipUnless(yaml is not None, "PyYAML is required to parse workflow YAML")
    def _assert_split_gradle_caches(self, data: dict, label: str) -> None:
        jobs = data["jobs"]
        build_job = jobs["build"]
        dep_restore = _find_step(build_job, "gradle-cache")
        dep_paths = dep_restore["with"]["path"]
        self.assertIn("~/.gradle/caches/modules-2", dep_paths, label)
        self.assertIn("~/.gradle/wrapper", dep_paths, label)
        self.assertNotIn("build-cache-1", dep_paths, label)

        bc_restore = _find_step(build_job, "gradle-buildcache")
        self.assertEqual(bc_restore["with"]["path"].strip(), "~/.gradle/caches/build-cache-1", label)
        self.assertTrue(bc_restore["with"]["key"].startswith("gradle-buildcache-v2-"), label)
        self.assertIn("${{ github.sha }}", bc_restore["with"]["key"], label)
        self.assertIn("gradle-buildcache-", bc_restore["with"]["restore-keys"], label)

        save_steps = [
            s for s in build_job["steps"]
            if isinstance(s, dict) and str(s.get("uses", "")).startswith("actions/cache/save@")
        ]
        if label.startswith("client/"):
            self.assertEqual(len(save_steps), 2, f"{label}: expected separate dependency and build-cache saves")
        else:
            # One dependency cache for the three jobs, saved by the lint job with everything they need.
            self.assertEqual(len(save_steps), 1, label)
            keys = {name: _find_step(jobs[name], "gradle-cache")["with"]["key"] for name in ("build", "lint", "unit-tests")}
            self.assertEqual(len(set(keys.values())), 1, keys)
            steps = jobs["lint"]["steps"]
            save = next(i for i, s in enumerate(steps) if "gradle-cache.outputs.cache-primary-key" in str(s.get("with")))
            fill = steps[save - 1]
            self.assertIn("--init-script gradle/download-dependencies.init.gradle", fill["run"])
            self.assertEqual(fill["if"], steps[save]["if"])
            self.assertFalse(any("cache/save@" in str(s.get("uses")) for s in jobs["unit-tests"]["steps"]))
            # The Android images are a download, not a cache, and never from the rate-limited repository.
            self.assertNotIn("robolectric", str([s.get("with") for s in jobs["unit-tests"]["steps"]]))
            tests = next(s for s in jobs["unit-tests"]["steps"] if "-PtestShard" in s.get("run", ""))
            self.assertEqual(tests["env"], {"NIGHTJAR_ROBOLECTRIC_MIRROR": "1"})
            self.assertIn("System.getenv('NIGHTJAR_ROBOLECTRIC_MIRROR') == '1'", APP_BUILD_GRADLE.read_text(encoding="utf-8"))
        bc_save = next(s for s in save_steps if "build-cache-1" in s["with"]["path"])
        self.assertIn("github.ref == 'refs/heads/main'", bc_save["if"], label)
        self.assertIn("steps.gradle-buildcache.outputs.cache-primary-key", bc_save["with"]["key"], label)

        prune = next(s for s in build_job["steps"] if "scripts/prune_gradle_buildcache.py" in s.get("run", ""))
        self.assertLess(build_job["steps"].index(prune), build_job["steps"].index(bc_save))
        self.assertIn("github.ref == 'refs/heads/main'", prune["if"])
        self.assertNotEqual(build_job.get("permissions", {}).get("actions"), "write")
        # Rubylight's trim-caches.yml does this for all of its workflows (tools/test_trim_caches.py).
        self.assertEqual("trim-cache" in jobs, label.startswith("client/"))
        if "trim-cache" in jobs:
            cleanup = jobs["trim-cache"]
            self.assertEqual(cleanup["permissions"], {"actions": "write"})
            self.assertEqual(cleanup["needs"], "build")
            self.assertIn("github.ref == 'refs/heads/main'", cleanup["if"])
            self.assertFalse(any("uses" in step for step in cleanup["steps"]))

        for job_name in ("lint", "unit-tests"):
            job = jobs[job_name]
            job_dep = _find_step(job, "gradle-cache")
            self.assertNotIn("build-cache-1", job_dep["with"]["path"], f"{label}:{job_name}")
            job_bc = _find_step(job, "gradle-buildcache")
            self.assertEqual(job_bc["with"], bc_restore["with"], f"{label}:{job_name}")

        for job_name in ("build", "lint", "unit-tests"):
            runs = "\n".join(s.get("run", "") for s in jobs[job_name]["steps"] if isinstance(s, dict))
            self.assertIn("bash scripts/ci-gradle.sh", runs, f"{label}:{job_name} lost 429 retry wrapper")
            self.assertIn("--build-cache", runs, f"{label}:{job_name} should enable --build-cache")

    @unittest.skipUnless(yaml is not None, "PyYAML is required to parse workflow YAML")
    def _assert_four_shards_and_pr_scoping(self, data: dict, label: str, *, full_expr: str) -> None:
        jobs = data["jobs"]
        unit_job = jobs["unit-tests"]
        self.assertEqual(unit_job["name"], "unit-tests (${{ matrix.shard }}/4)", label)
        self.assertEqual(unit_job["strategy"]["matrix"]["shard"], [1, 2, 3, 4], label)
        unit_runs = "\n".join(s.get("run", "") for s in unit_job["steps"] if isinstance(s, dict))
        self.assertIn("-PtestShard=${{ matrix.shard }}/4", unit_runs, label)

        build_steps = jobs["build"]["steps"]
        proto_step = next(s for s in build_steps if isinstance(s, dict) and "protocol/build-android.sh" in s.get("run", ""))
        self.assertIn("ANDROID_ABIS=arm64-v8a", proto_step["run"], label)
        self.assertEqual(proto_step["env"]["FULL_ANDROID_BUILD"], full_expr, label)
        full_build = next(s for s in build_steps if isinstance(s, dict) and s.get("name") == "Build debug and release APKs")
        self.assertIn(":app:assembleRelease", full_build["run"], label)
        pr_build = next(s for s in build_steps if isinstance(s, dict) and s.get("name") == "Build single-ABI debug APK")
        self.assertIn("-PabiFilters=arm64-v8a", pr_build["run"], label)
        self.assertIn("-PrustProfile=android-dev", pr_build["run"], label)
        self.assertNotIn("assembleRelease", pr_build["run"], label)

        lint_steps = jobs["lint"]["steps"]
        full_lint = next(s for s in lint_steps if isinstance(s, dict) and s.get("name") == "Lint debug and release")
        self.assertIn(":app:lintRelease", full_lint["run"], label)
        self.assertEqual(full_lint["if"], full_build["if"], label)
        self.assertIn("-PrustProfile=android-ci", full_build["run"], label)
        self.assertIn("-x lintVitalRelease -x lintVitalAnalyzeRelease", full_build["run"], label)
        if "prerelease_tag" in (_workflow_on(data).get("workflow_dispatch") or {}).get("inputs", {}):
            self.assertIn("!inputs.prerelease_tag && '-PrustProfile=android-ci", full_build["run"], label)
        pr_lint = next(s for s in lint_steps if isinstance(s, dict) and s.get("name") == "Lint debug")
        self.assertIn(":app:lintDebug", pr_lint["run"], label)
        self.assertNotIn("lintRelease", pr_lint["run"], label)

    @unittest.skipUnless(yaml and os.name != "nt" and shutil.which("jq"), "requires PyYAML, bash and jq")
    def test_cache_cleanup_only_deletes_older_main_snapshots_after_upload(self):
        main = "refs/heads/main"
        entries = [
            dict(id=1, ref=main, key="gradle-buildcache-v2-saved", createdAt="2026-03-01"),
            dict(id=2, ref=main, key="gradle-buildcache-old", createdAt="2026-01-01"),
            dict(id=3, ref=main, key="gradle-build-deps", createdAt="2026-01-01"),
            dict(id=4, ref="refs/pull/42/merge", key="gradle-buildcache-pr", createdAt="2026-01-01"),
        ]
        # Mock both API operations, including cases where the upload failed or a newer run won.
        stub = """gh() {
          case "$1 $2" in
            "cache list") echo "$ENTRIES" ;;
            "cache delete") echo "$3" ;;
            *) exit 1 ;;
          esac
        }
        """
        for path in (MIRROR_WORKFLOW,):
            job = yaml.safe_load(path.read_text(encoding="utf-8"))["jobs"]["trim-cache"]
            for key, deleted in ((entries[0]["key"], "2"), ("missing", ""), (entries[1]["key"], "")):
                result = subprocess.run(
                    ["bash", "-eo", "pipefail", "-c", stub + job["steps"][0]["run"]],
                    env=dict(os.environ, GITHUB_REF=main, GITHUB_REPOSITORY="test/repo",
                             SAVED_KEY=key, ENTRIES=json.dumps(entries)),
                    text=True, capture_output=True, check=True,
                )
                self.assertEqual(result.stdout.strip(), deleted, (path, key))

    @unittest.skipUnless(yaml is not None, "PyYAML is required to parse workflow YAML")
    def test_mirror_android_workflow_removes_push_trigger_and_splits_caches(self):
        data = yaml.safe_load(MIRROR_WORKFLOW.read_text(encoding="utf-8"))
        triggers = _workflow_on(data)
        self.assertNotIn("push", triggers)
        self.assertIn("pull_request", triggers)
        self.assertIn("workflow_dispatch", triggers)
        self._assert_split_gradle_caches(data, "client/.github/workflows/android.yml")
        self._assert_four_shards_and_pr_scoping(
            data,
            "client/.github/workflows/android.yml",
            full_expr="${{ github.event_name == 'workflow_dispatch' }}",
        )

    @unittest.skipUnless(yaml is not None, "PyYAML is required to parse workflow YAML")
    def test_root_nightjar_android_workflow_coalesces_main_and_splits_caches(self):
        if not ROOT_WORKFLOW.is_file():
            self.skipTest("Rubylight root workflow absent in standalone mirror checkout")
        data = yaml.safe_load(ROOT_WORKFLOW.read_text(encoding="utf-8"))
        concurrency = data["concurrency"]
        self.assertEqual(
            concurrency["group"],
            "nightjar-android-${{ github.ref }}${{ github.event_name == 'schedule' && '-weekly' || '' }}"
            "${{ github.event.action == 'labeled' && github.event.label.name != 'full checks' && github.run_id || '' }}",
        )
        self.assertTrue(concurrency["cancel-in-progress"])
        self._assert_split_gradle_caches(data, ".github/workflows/nightjar-android.yml")
        self._assert_four_shards_and_pr_scoping(
            data,
            ".github/workflows/nightjar-android.yml",
            full_expr="${{ github.event_name != 'pull_request' }}",
        )


class GradleScriptContractTests(unittest.TestCase):
    def setUp(self):
        self.text = APP_BUILD_GRADLE.read_text(encoding="utf-8")

    def test_preserves_application_id_signing_and_two_jvm_forks(self):
        self.assertIn('applicationId "com.butterpollo.client"', self.text)
        self.assertIn("signingConfigs {", self.text)
        self.assertIn("verifyReleaseSigning", self.text)
        self.assertIn("maxParallelForks = (project.findProperty('unitTestForks') ?: '2') as int", self.text)

    def test_tier_worker_lifetimes_and_filter_override_guards(self):
        self.assertIn("parseNonNegativeForkEvery('unitTestForkEvery', 16)", self.text)
        self.assertIn("parseNonNegativeForkEvery('unitTestRoboLiteForkEvery', 32)", self.text)
        self.assertIn("registerDebugTierTask('testDebugPureUnitTest', 'pure', pureClasses, 1, 0, '1g')", self.text)
        self.assertIn(
            "registerDebugTierTask('testDebugRobolectricLiteUnitTest', 'robo-lite',\n"
            "                    roboLiteClasses, unitTestConfiguredForks, unitTestRoboLiteForkEvery, '2g')",
            self.text,
        )
        self.assertIn(
            "def unitTestSplitActive = unitTestRubylightList == null && !unitTestFastTests && !unitTestHasCliFilter",
            self.text,
        )
        self.assertIn("arg == '--tests' || arg.startsWith('--tests=')", self.text)
        self.assertIn("if (unitTestSplitActive) {", self.text)
        self.assertIn("} else if (unitTestSplitActive && testTask.name == 'testDebugUnitTest') {", self.text)
        self.assertIn("} else if (unitTestFastTests) {", self.text)
        self.assertIn("if (unitTestRubylightList != null) {", self.text)
        self.assertIn("src/testDebug/java", self.text)
        self.assertIn("findIndirectActivityTests(", self.text)
        self.assertIn("protocol/client/tests/fixtures/tls", self.text)
        self.assertIn("extractConfigSdks(", self.text)
        self.assertIn("VERSION_CODES", self.text)

    def test_cargo_android_build_cache_inputs_and_parallel_isolation(self):
        cargo_section = self.text[self.text.index("abstract class CargoAndroidBuild") : self.text.index("abstract class CargoHostBuild")]
        self.assertIn("@InputFiles @PathSensitive(PathSensitivity.RELATIVE) @IgnoreEmptyDirectories", cargo_section)
        self.assertIn("@Input\n    abstract Property<String> getNdkVersion()", cargo_section)
        self.assertIn("@Input\n    abstract Property<String> getRustcVersion()", cargo_section)
        self.assertIn("@Input\n    abstract Property<String> getCargoProfile()", cargo_section)
        self.assertIn("@Internal\n    abstract Property<String> getNdkPath()", cargo_section)
        self.assertIn("@Internal\n    abstract Property<Integer> getAbiParallelism()", cargo_section)
        self.assertIn('new File(targetRoot, "abi-group-${groupIdx}")', cargo_section)
        self.assertIn("'--target-dir'", cargo_section)
        self.assertIn("partitionAbis(", cargo_section)
        # Gradle instantiates abstract task classes via generated subclasses (_Decorated),
        # so Groovy closure dispatch inside @TaskAction cannot resolve private superclass methods.
        self.assertIn("    void buildSingleAbi(", cargo_section)
        self.assertNotRegex(cargo_section, r"(?m)^\s*private\s+")

    def test_a_changed_engine_runs_the_tests_again(self):
        # As a mere dependency its content is not in the tests' cache key: old results come back.
        self.assertNotIn("dependsOn('buildHostNightjarCore')", self.text)
        self.assertEqual(2, self.text.count(".inputs.files(tasks.named('buildHostNightjarCore'))"))

    def test_every_crate_of_the_android_library_is_an_input(self):
        """A crate missing here ships the old libnightjar_core.so from the build cache after a change in it."""
        protocol = CLIENT_ROOT / "protocol"
        crates, todo = set(), ["android"]
        while todo:
            name = todo.pop()
            if name in crates:
                continue
            crates.add(name)
            manifest = (protocol / name / "Cargo.toml").read_text(encoding="utf-8")
            shipped = re.split(r"(?m)^\[dev-dependencies\]", manifest)[0]
            todo += [os.path.normpath(f"{name}/{path}") for path in re.findall(r'\bpath = "(\.\./[^"]+)"', shipped)]
        self.assertLessEqual({"android", "client", "engine", "gamestream", "vendor/rusty_enet"}, crates)
        sources = re.search(r"def androidRustSources = fileTree\(protocolRoot\) \{(.*?)\n\}", self.text, re.S)
        for crate in sorted(crates):
            self.assertIn(f"'{crate}/**/*.rs'", sources.group(1))

    def test_abi_partitioning_behavior(self):
        all_abis = ["arm64-v8a", "armeabi-v7a", "x86", "x86_64"]
        self.assertEqual(partition_abis(["arm64-v8a"], 2), [["arm64-v8a"]])
        self.assertEqual(partition_abis(all_abis, 1), [all_abis])
        self.assertEqual(partition_abis(all_abis, 2), [["arm64-v8a", "x86"], ["armeabi-v7a", "x86_64"]])
        self.assertEqual(partition_abis(all_abis, 8), [[a] for a in all_abis])
        self.assertEqual(partition_abis([], 2), [])


class TestShardPlannerTests(unittest.TestCase):
    def _discover_repo_sources(self) -> dict[str, Path]:
        result: dict[str, Path] = {}
        for root in (TEST_SRC_ROOT, TEST_DEBUG_SRC_ROOT):
            if not root.is_dir():
                continue
            for path in sorted(root.rglob("*")):
                if path.is_file() and (path.name.endswith(".java") or path.name.endswith(".kt")):
                    rel = re.sub(r"\.(java|kt)$", "", path.relative_to(root).as_posix())
                    result[rel] = path
        return result

    def test_real_suite_partition_is_complete_disjoint_deterministic_and_balanced(self):
        all_sources = self._discover_repo_sources()
        test_files = {rel: path for rel, path in all_sources.items() if rel.endswith("Test")}
        indirect_activity = find_indirect_activity_tests(all_sources)
        self.assertGreater(len(test_files), 100)
        # Debug-only tests under src/testDebug/java must never be dropped by the 3-tier split or sharding.
        self.assertIn("com/limelight/demo/DemoModeTest", test_files)
        self.assertIn("com/limelight/demo/DemoSampleTest", test_files)
        self.assertEqual(
            classify_tier(test_files["com/limelight/demo/DemoModeTest"].read_text(encoding="utf-8")),
            "robo-activity",
        )
        self.assertEqual(
            classify_tier(test_files["com/limelight/demo/DemoSampleTest"].read_text(encoding="utf-8")),
            "pure",
        )

        timings = load_timing_map(CLIENT_ROOT / "app/test-shard-timings.properties")
        self.assertTrue(timings.keys() & test_files.keys())
        measured = shard_inputs(test_files, timings, indirect_activity)
        estimated = shard_inputs(test_files, {}, indirect_activity)
        for total in (1, 2, 3, 4):
            shards = plan_shards(measured, total)
            self.assertEqual(len(shards), total)
            combined = [item for shard in shards for item in shard]
            self.assertEqual(len(combined), len(test_files), f"shard total={total}")
            self.assertEqual(set(combined), set(test_files.keys()), f"shard total={total}")
            tier_union: list[str] = []
            for idx, shard in enumerate(shards, 1):
                self.assertEqual(shard, sorted(shard))
                for other_idx, other in enumerate(shards, 1):
                    if idx != other_idx:
                        self.assertEqual(set(shard) & set(other), set(), f"overlap {idx}/{other_idx} of {total}")
                tiers = partition_by_tier(test_files, shard, indirect_activity)
                shard_tiers = [item for items in tiers.values() for item in items]
                self.assertEqual(len(shard_tiers), len(shard), f"tier total mismatch shard {idx}/{total}")
                self.assertEqual(set(shard_tiers), set(shard), f"tier union mismatch shard {idx}/{total}")
                tier_union.extend(shard_tiers)
            self.assertEqual(set(tier_union), set(test_files.keys()), f"full tier union total={total}")

        # Full-suite tier partition is also exact and pairwise disjoint.
        all_tiers = partition_by_tier(test_files, sorted(test_files.keys()), indirect_activity)
        tier_names = ("pure", "robo-lite", "robo-activity")
        for i, name in enumerate(tier_names):
            for other in tier_names[i + 1 :]:
                self.assertEqual(set(all_tiers[name]) & set(all_tiers[other]), set())
        self.assertEqual(
            set(all_tiers["pure"]) | set(all_tiers["robo-lite"]) | set(all_tiers["robo-activity"]),
            set(test_files.keys()),
        )
        # No pure JUnit suite may reference an Activity-launching helper.
        self.assertEqual(set(all_tiers["pure"]) & indirect_activity, set())

        # Converted native API / console / audio suites and comment-only Robolectric mentions stay pure JUnit.
        for rel in (
            "com/limelight/console/HomeModelTest",
            "com/limelight/console/NativeMenuControllerTest",
            "com/limelight/console/PlayPlanTest",
            "com/limelight/demo/DemoSampleTest",
            "com/limelight/nativeapi/ConsoleRepositoryTest",
            "com/limelight/nativeapi/NativeApiClientTest",
            "com/limelight/nativeapi/NativeCoopTest",
            "com/limelight/nativeapi/NativeLibraryFieldsTest",
            "com/limelight/nativeapi/NativeWorkstationAgentTest",
            "com/limelight/nativeapi/NativeWorkstationWorkspacesTest",
            "com/limelight/nvstream/NvConnectionMuteAudioTest",
            "com/limelight/policy/PolicyTraceTest",
            "com/limelight/utils/RedactedLogContractTest",
        ):
            self.assertIn(rel, all_tiers["pure"], f"{rel} should run as pure JUnit")
        self.assertIn("com/limelight/nativeapi/ConsoleRepositoryWakeTest", all_tiers["robo-lite"])
        self.assertIn("com/limelight/nativeapi/NativeApiLowFixesTest", all_tiers["robo-lite"])
        self.assertIn("com/limelight/binding/video/MediaCodecSetupSizeTest", all_tiers["robo-activity"])
        self.assertNotIn("com/limelight/binding/video/HealthSampleSkipTest", test_files)
        pem_test_src = test_files["com/limelight/nativeapi/NativeApiLowFixesTest"].read_text(encoding="utf-8")
        self.assertIn("HostEndpoint.of(", pem_test_src)
        self.assertIn("theEndpointCarriesTheHostTheIdentityAndAPemCertificate", pem_test_src)

        # Tests that launch Activities indirectly via shared helpers or cross-test imports stay in robo-activity.
        for rel in (
            "com/limelight/AutoQuickSuspendTest",
            "com/limelight/AppViewRecoveryPreviewTest",
            "com/limelight/GameActionRefreshTest",
            "com/limelight/GameDialogLifecycleTest",
            "com/limelight/GamePadKeyboardNavigationTest",
            "com/limelight/GamePcKeyboardOverlayTest",
            "com/limelight/GameRateChangeBitratePolicyTest",
            "com/limelight/GameRecoveryChromaTest",
            "com/limelight/GameRecoveryMoveTest",
            "com/limelight/GameSafeFitTouchTest",
            "com/limelight/GameTerminationFlowTest",
            "com/limelight/GameTouchGesturesTest",
            "com/limelight/PcViewFirstRunTest",
            "com/limelight/PcViewFocusAndTvTest",
            "com/limelight/PcViewHostActionsTest",
            "com/limelight/binding/input/pad/ClassicLayoutMigrationGeometryTest",
            "com/limelight/binding/input/pad/ClassicLayoutMigrationTest",
            "com/limelight/binding/input/pad/ModernControllerEditorTest",
            "com/limelight/binding/input/pad/ModernControllerLayoutAndVisualsTest",
            "com/limelight/binding/input/pad/ModernControllerPointerPadTest",
            "com/limelight/binding/input/pad/ModernControllerTest",
            "com/limelight/binding/input/pad/PadControlViewRedrawTest",
            "com/limelight/binding/input/pad/PadControllerLayoutsTest",
            "com/limelight/binding/input/pad/PadDualActionAndSwitchTest",
            "com/limelight/binding/input/pad/PadEditorStudioTest",
            "com/limelight/binding/input/pad/PadNamedPresetsTest",
            "com/limelight/binding/input/pad/PadReachTest",
            "com/limelight/binding/input/pad/PadStudioInspectorTest",
            "com/limelight/console/GameDetailOpenPlayRecoveryTest",
            "com/limelight/console/HomeShellOfflineWakeTest",
            "com/limelight/console/HomeShellTest",
            "com/limelight/console/LibraryRecoveryPreviewTest",
        ):
            self.assertIn(rel, indirect_activity, f"{rel} should be detected as indirect Activity test")
            self.assertIn(rel, all_tiers["robo-activity"], f"{rel} should run in robo-activity")

        # Shard 1 always covers every distinct @Config(sdk = ...) version (including 26 and 32).
        all_sdks: set[int] = set()
        for path in test_files.values():
            all_sdks.update(extract_config_sdks(path.read_text(encoding="utf-8")))
        self.assertIn(26, all_sdks)
        self.assertIn(32, all_sdks)
        for entries, timing_map in ((measured, timings), (estimated, {})):
            for total in (2, 3, 4):
                shards = plan_shards(entries, total)
                self.assertEqual(shards, plan_shards(entries[::-1], total))
                shard1_sdks: set[int] = set()
                for rel in shards[0]:
                    shard1_sdks.update(extract_config_sdks(test_files[rel].read_text(encoding="utf-8")))
                self.assertEqual(shard1_sdks, all_sdks, f"shard 1/{total} missing SDKs: {all_sdks - shard1_sdks}")
                weights = [sum(estimate_weight(r, test_files[r], timing_map, indirect_activity) for r in shard)
                           for shard in shards]
                self.assertLess((max(weights) - min(weights)) / max(weights), 0.02,
                                f"skewed weights for {total} shards: {weights}")

        # Without measured runtimes, the heuristics also balance the number of Robolectric suites.
        for total in (2, 4):
            shards = plan_shards(estimated, total)
            robo_counts = [
                sum(1 for r in s if classify_tier(test_files[r].read_text(encoding="utf-8"), r, indirect_activity) != "pure")
                for s in shards
            ]
            max_robo_skew = max(12, sum(robo_counts) // (12 * total))
            self.assertLessEqual(
                max(robo_counts) - min(robo_counts),
                max_robo_skew,
                f"skewed Robolectric suites for {total} shards: {robo_counts} (limit {max_robo_skew})",
            )

    def test_indirect_activity_helper_classification_and_shadow_exclusion(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            files: dict[str, Path] = {}
            specs = {
                "com/example/BaseHarness": (
                    "package com.example;\n"
                    "class BaseHarness { void open() { Robolectric.buildActivity(Object.class).setup(); } }\n"
                ),
                "com/example/WrapperHarness": (
                    "package com.example;\n"
                    "class WrapperHarness { BaseHarness b = new BaseHarness(); }\n"
                ),
                "com/other/UsesTransitiveTest": (
                    "package com.other;\n"
                    "import com.example.WrapperHarness;\n"
                    "import org.robolectric.RobolectricTestRunner;\n"
                    "@RunWith(RobolectricTestRunner.class)\n"
                    "class UsesTransitiveTest { WrapperHarness h; @Test void t() {} }\n"
                ),
                "com/other/LauncherTest": (
                    "package com.other;\n"
                    "import org.robolectric.RobolectricTestRunner;\n"
                    "@RunWith(RobolectricTestRunner.class)\n"
                    "class LauncherTest {\n"
                    "  @Implements(Object.class) public static class FakeShadow {}\n"
                    "  static class Harness {}\n"
                    "  static void launch() { Robolectric.buildActivity(Object.class); }\n"
                    "  @Test void t() {}\n"
                    "}\n"
                ),
                "com/other/UsesStaticHelperTest": (
                    "package com.other;\n"
                    "import static com.other.LauncherTest.launch;\n"
                    "import org.robolectric.RobolectricTestRunner;\n"
                    "@RunWith(RobolectricTestRunner.class)\n"
                    "class UsesStaticHelperTest { @Test void t() { launch(); } }\n"
                ),
                "com/other/UsesShadowOnlyTest": (
                    "package com.other;\n"
                    "import com.other.LauncherTest.FakeShadow;\n"
                    "import org.robolectric.RobolectricTestRunner;\n"
                    "@RunWith(RobolectricTestRunner.class)\n"
                    "@Config(shadows = FakeShadow.class)\n"
                    "class UsesShadowOnlyTest { @Test void t() {} }\n"
                ),
                "com/other/CommentOnlyTest": (
                    "package com.other;\n"
                    "import org.robolectric.RobolectricTestRunner;\n"
                    "@RunWith(RobolectricTestRunner.class)\n"
                    "// Robolectric.buildActivity(Object.class) and BaseHarness\n"
                    "class CommentOnlyTest { @Test void t() {} }\n"
                ),
                "com/other/PureMentionTest": (
                    "package com.other;\n"
                    "class PureMentionTest { @Test void t() {} }\n"
                ),
            }
            for rel, body in specs.items():
                p = root / (Path(rel).name + ".java")
                p.write_text(body, encoding="utf-8")
                files[rel] = p
            indirect = find_indirect_activity_tests(files)
            self.assertEqual(
                indirect,
                {"com/other/UsesTransitiveTest", "com/other/UsesStaticHelperTest"},
            )
            tiers = partition_by_tier(files, [k for k in files if k.endswith("Test")], indirect)
            self.assertEqual(
                tiers["robo-activity"],
                [
                    "com/other/LauncherTest",
                    "com/other/UsesStaticHelperTest",
                    "com/other/UsesTransitiveTest",
                ],
            )
            self.assertEqual(
                tiers["robo-lite"],
                ["com/other/CommentOnlyTest", "com/other/UsesShadowOnlyTest"],
            )
            self.assertEqual(tiers["pure"], ["com/other/PureMentionTest"])

    def test_shard1_pins_rare_numeric_and_version_code_sdks(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            files: dict[str, Path] = {}
            specs = {
                "com/limelight/HeavyATest": "@RunWith(RobolectricTestRunner.class) @Config(sdk = 29) class HeavyATest { @Test void a(){} @Test void b(){} @Test void c(){} @Test void d(){} }",
                "com/limelight/HeavyBTest": "@RunWith(RobolectricTestRunner.class) @Config(sdk = 29) class HeavyBTest { @Test void a(){} @Test void b(){} @Test void c(){} }",
                "com/limelight/RareOreoTest": "@RunWith(RobolectricTestRunner.class) @Config(sdk = Build.VERSION_CODES.O) class RareOreoTest { @Test void a(){} }",
                "com/limelight/Rare32Test": "@RunWith(RobolectricTestRunner.class) @Config(sdk = 32) class Rare32Test { @Test void a(){} }",
                "com/limelight/LightPureTest": "class LightPureTest { @Test void a(){} }",
            }
            for rel, body in specs.items():
                p = root / (Path(rel).name + ".java")
                p.write_text(body + "\n", encoding="utf-8")
                files[rel] = p
            all_shards = plan_shards(shard_inputs(files, {}), 4)
            shard1 = all_shards[0]
            self.assertIn("com/limelight/RareOreoTest", shard1)
            self.assertIn("com/limelight/Rare32Test", shard1)
            self.assertIn("com/limelight/HeavyBTest", shard1)
            self.assertEqual(set().union(*all_shards), set(files.keys()))
            self.assertEqual(sum(len(s) for s in all_shards), len(files))

    def test_timing_refresh_requires_a_complete_passing_run(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            tier = root / "testDebugPureUnitTest"
            tier.mkdir()
            report = tier / "TEST-com.example.SmallTest.xml"
            suite = '<testsuite name="com.example.SmallTest" time="0.123" failures="0" errors="0"/>'
            report.write_text(suite, encoding="utf-8")
            self.assertEqual(measure(root, {"com/example/SmallTest"}), {"com/example/SmallTest": 123})
            with self.assertRaisesRegex(ValueError, "missing"):
                measure(root, {"com/example/SmallTest", "com/example/MissingTest"})
            report.write_text(suite.replace('failures="0"', 'failures="1"'), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "Failed tests"):
                measure(root, {"com/example/SmallTest"})

    def test_timing_map_overrides_heuristics_and_separates_heavy_adjacent_classes(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            files: dict[str, Path] = {}
            for name in ("AHeavyTest", "BHeavyTest", "CLightTest", "DLightTest"):
                p = root / f"{name}.java"
                p.write_text("public class " + name + " { @Test void t() {} }\n", encoding="utf-8")
                files[f"com/limelight/{name}"] = p

            timing_file = root / "test-shard-timings.properties"
            timing_file.write_text(
                "# measured timings in ms\n"
                "com.limelight.AHeavyTest.java = 45000\n"
                "com/limelight/BHeavyTest = 44000\n"
                "com.limelight.CLightTest = 500\n"
                "com/limelight/DLightTest = 400\n"
                "malformed_line_without_equals\n"
                "com.limelight.IgnoredZero = 0\n",
                encoding="utf-8",
            )
            timings = load_timing_map(timing_file)
            self.assertEqual(timings["com/limelight/AHeavyTest"], 45000)
            self.assertEqual(timings["com/limelight/BHeavyTest"], 44000)
            self.assertNotIn("com/limelight/IgnoredZero", timings)

            shard1, shard2 = plan_shards(shard_inputs(files, timings), 2)
            # Heavy classes must be placed on opposite shards.
            self.assertNotEqual(
                "com/limelight/AHeavyTest" in shard1,
                "com/limelight/BHeavyTest" in shard1,
            )
            self.assertEqual(set(shard1) | set(shard2), set(files.keys()))
            self.assertEqual(set(shard1) & set(shard2), set())

    def test_a_windows_checkout_gets_the_same_shards(self):
        """CRLF makes every file longer. One half from Linux and one from Windows left out 320 classes."""
        gradle = APP_BUILD_GRADLE.read_text(encoding="utf-8")
        self.assertIn("long size = file.length() - text.count('\\r')", gradle)
        with tempfile.TemporaryDirectory() as td:
            weights = []
            for name, newline in (("linux", "\n"), ("windows", "\r\n")):
                path = Path(td) / name / "LongTest.java"
                path.parent.mkdir()
                lines = ["class LongTest {", *["    // line"] * 400, "    @Test void t() {}", "}", ""]
                path.write_bytes(newline.join(lines).encode())
                weights.append(estimate_weight("com/limelight/LongTest", path, {}))
            self.assertEqual(weights[0], weights[1])


if __name__ == "__main__":
    unittest.main()
