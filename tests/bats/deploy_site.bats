#!/usr/bin/env bats
# The site is uploaded once, by a job the deployment waits for (KT-2628).

WORKFLOW="${BATS_TEST_DIRNAME}/../../.github/workflows/deploy-site.yml"

# job <name>: the lines of that job.
job() {
    awk -v name="  $1:" '$0 == name { on = 1; next } on && /^  [a-z]/ { exit } on' "$WORKFLOW"
}

@test "deploy-site: one upload, in a job that does not deploy" {
    [ "$(grep -c 'uses: actions/upload-pages-artifact@' "$WORKFLOW")" -eq 1 ]
    job upload | grep -q 'uses: actions/upload-pages-artifact@'
    [ "$(job upload | grep -c 'uses: actions/deploy-pages@')" -eq 0 ]
}

@test "deploy-site: the deployment needs the upload and can fail the run" {
    [ "$(grep -c 'uses: actions/deploy-pages@' "$WORKFLOW")" -eq 1 ]
    job deploy | grep -qx '    needs: upload'
    job deploy | grep -q 'uses: actions/deploy-pages@'
    job deploy | grep -q 'name: github-pages'
    job deploy | grep -qF 'url: ${{ steps.deployment.outputs.page_url }}'
    # Neither would let a failed upload or deployment read as a success.
    [ "$(grep -cE 'continue-on-error:|if: *(always|failure)' "$WORKFLOW")" -eq 0 ]
}
