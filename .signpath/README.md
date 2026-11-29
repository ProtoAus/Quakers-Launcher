# Signing WOS-Launcher.exe (SignPath Foundation)

Policy page: <https://proto.bar/worldofsurf/codesigning.html>. Workflow: `.github/workflows/windows.yml`.

Every push and pull request builds and tests the exe on a GitHub-hosted Windows runner and uploads it unsigned
(artifact `WOS-Launcher-unsigned`, plus `provenance`). Signing happens only when someone runs the workflow by hand
on `main` with **sign** ticked (Actions -> windows -> Run workflow); the request then waits for an approver in
SignPath, and the signed exe is uploaded as `WOS-Launcher-signed`.

## One-time setup after SignPath Foundation accepts the project

1. In SignPath: link the predefined **GitHub.com** trusted build system to the project, keep origin verification on,
   allowed branch `main`. Add the artifact configuration from `artifact-configurations/wos-launcher.xml` with the slug
   `wos-launcher`.
2. In SignPath: create an API token for a user with submitter rights on the signing policy.
3. In GitHub (Settings -> Secrets and variables -> Actions):
   - secret `SIGNPATH_API_TOKEN` = the token;
   - variable `SIGNPATH_ORGANIZATION_ID` = the organization id;
   - variables `SIGNPATH_PROJECT_SLUG` (default `Quakers-Launcher`), `SIGNPATH_SIGNING_POLICY_SLUG` (default
     `release-signing`) and `SIGNPATH_ARTIFACT_CONFIGURATION_SLUG` (default `wos-launcher`) only if yours differ.

Everyone on the team uses multi-factor authentication on GitHub and SignPath.
