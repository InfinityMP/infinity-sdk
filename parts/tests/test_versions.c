// SPDX-License-Identifier: MIT
// The version order (updater/upd_semver.c).
#undef NDEBUG
#include "../include/infinity_product.h"
#include "../updater/upd_semver.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static void semver(void) {
    InfpUpdSemVer a, b;
    static const char *const bad[] = {"", "1", "1.2", "1.2.3.4", "01.2.3", "1.02.3", "1.2.3-", "1.2.3-rc..1", "1.2.3-01", "v1.2.3", "1.2.x",
                                      "1.2.3 ", "1.2.3-rc 1", "1.2.3+", "1234567890.1.1"};
    for (size_t i = 0; i < sizeof bad / sizeof bad[0]; i++) assert(!infp_upd_semver_parse(bad[i], &a));
    assert(infp_upd_semver_parse("1.2.3", &a) && a.major == 1 && a.minor == 2 && a.patch == 3 && !a.pre[0]);
    assert(infp_upd_semver_parse("1.5.1-rc.2+build.7", &a) && !strcmp(a.pre, "rc.2") && infp_upd_semver_is_rc(&a));
    assert(infp_upd_semver_parse("0.1.20-" INFINITY_PRODUCT_ID ".1", &a) && !infp_upd_semver_is_rc(&a));
    // ascending, each older than the next (semver.org, section 11)
    static const char *const order[] = {"0.9.9",      "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta", "1.0.0-beta.2",
                                        "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0-rc.2",    "1.0.0-rc.10",      "1.0.0",      "1.0.1",
                                        "1.1.0",      "1.10.0",      "2.0.0"};
    for (size_t i = 0; i + 1 < sizeof order / sizeof order[0]; i++) {
        assert(infp_upd_semver_parse(order[i], &a) && infp_upd_semver_parse(order[i + 1], &b));
        assert(infp_upd_semver_cmp(&a, &b) < 0 && infp_upd_semver_cmp(&b, &a) > 0 && infp_upd_semver_cmp(&a, &a) == 0);
        assert(infp_upd_semver_older(order[i], order[i + 1]) && !infp_upd_semver_older(order[i + 1], order[i]));
    }
    assert(!infp_upd_semver_older("dev", "1.0.0") && !infp_upd_semver_older("1.0.0", "dev") && !infp_upd_semver_older("1.0.0", "1.0.0+x"));
    for (int i = 0; i < 3; i++) {
        static const char *const rc[] = {"1.0.0-rc1", "1.0.0-rc.1.fix", "1.0.0-beta.1"};
        assert(infp_upd_semver_parse(rc[i], &a) && !infp_upd_semver_is_rc(&a));
    }
    char text[INFP_UPD_SEMVER_TEXT];
    assert(infp_upd_tag_version("v1.5.0", &a, text) && !strcmp(text, "1.5.0"));
    assert(infp_upd_tag_version("v1.5.1-rc.1", &a, text) && infp_upd_tag_version("alpha-v1.5.1-rc.1", &a, text) && !strcmp(text, "1.5.1-rc.1"));
    assert(!infp_upd_tag_version("alpha-v1.5.1", &a, text) && !infp_upd_tag_version("1.5.0", &a, text) && !infp_upd_tag_version("nightly", &a, text) &&
           !infp_upd_tag_version("v1.5.0 --source x", &a, text) && !infp_upd_tag_version("alpha-v1.5.1-beta.1", &a, text));
    printf("versions: what parses, the semver order, release candidates, the tags of a release\n");
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    semver();
    printf("test_versions: OK\n");
    return 0;
}
