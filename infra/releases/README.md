# Where the templates of releases are

CloudFormation takes a template only from S3. `template.yaml` makes one public bucket for them, `harborforclubs-releases` in `us-east-1`, and the [install page](https://harborforclubs.com/install/) sends people there.

| Address | What it is |
| --- | --- |
| `v1.2.3/harbor.json` | The template of that release. Written once, never replaced or deleted |
| `v1.2.3/SHA256SUMS`, `v1.2.3/SHA256SUMS.sigstore.json` | Its hash, signed by the release workflow |
| `latest.json` | The number of the newest release. The one file that is written again |

The bucket itself refuses a second write to a release and every delete, also from an administrator. The role GitHub has can add a release and point to it. It cannot delete, and it cannot change the bucket's policy, versions or access.

An administrator of the account applies it once:

```sh
aws cloudformation deploy --region us-east-1 --stack-name harbor-releases --template-file infra/releases/template.yaml
```

Then the role for GitHub, with everything else that [infra/deploys](../deploys/README.md) was applied with:

```sh
aws cloudformation deploy --region us-east-1 --stack-name harbor-deploys --template-file infra/deploys/template.yaml \
  --capabilities CAPABILITY_NAMED_IAM --parameter-overrides Releases=yes
```

On GitHub, make the environment `releases`, let only tags `v*` use it, and put the output `ReleasesRole` in as its secret `AWS_ROLE`. Add `releases` to the variable `DEPLOYS`. Every release then starts the workflow **Install page** on its tag, which puts the template into the bucket. If that fails, run it again and choose the tag.

```sh
R=<owner>/<repository>
gh api -X PUT "repos/$R/environments/releases" -F "deployment_branch_policy[protected_branches]=false" -F "deployment_branch_policy[custom_branch_policies]=true"
gh api "repos/$R/environments/releases/deployment-branch-policies" -f name='v*' -f type=tag
gh secret set AWS_ROLE --repo "$R" --env releases
```

`template.yaml` is written from `infra/lib/releases.mjs`. Change that, then run `node infra/releases/build.mjs`.

## What a release says

Each release has a file `releases/<version>.md` in this repository, in plain words for whoever runs Harbor. **Settings**, **Updates** shows it above the button. A release is not built without it. Builds for a demo need none.

If the settings of the database, its engine version or its size of server are not those of the release before, the database restarts, and the build asks for this first line, with the time you measured:

```
Restarts the database: 10 seconds
```

Harbor shows it apart from the notes, also to an install that skipped the release with the change.

If the release makes something that AWS takes more than a few minutes for, add a line with the time you measured:

```
Slow steps: 40 minutes
```

The build can't tell this by itself. Harbor adds up the slow steps of every release that an install skipped. Above 25 minutes it doesn't start the update, and asks for an AWS administrator instead.

If a tag never became a release, keep its file. The next release brings its changes, so the build counts its lines too. Say again what was new, because only the text of the release's own file is shown.

## When Sigstore changes its key

A release is signed with a certificate from Sigstore. The updater and the installer know the key of that certificate authority, in `AUTHORITIES` in `infra/functions/updater.py` and `installer/lib/signature.mjs`. An install takes a release only if it knows the key it was signed with.

1. As soon as Sigstore announces a new key, in `trusted_root.json` of [root-signing](https://github.com/sigstore/root-signing), add it to both lists and publish a release. It is still signed with the old key.
2. Leave the old key in both lists until a release signed with the new key is out.

`latest.json` names, under `through`, the last release that was signed with each key. The build adds it. An install that doesn't know the key of the newest release updates to that one first, which brings the new key, and then to the newest. If AWS takes that update back, automatic updates try it again after three days, because no newer release can take its place.

After signing and before publishing, `accepted.mjs` asks the installer and the updater of this release and of the one before whether they accept the signature. If one refuses, nothing is published. If Sigstore changed its key without notice, no release can lead there anymore, and an AWS administrator has to update every install once with the newest installer. Publishing such a release means changing that check, so it is a decision and not an accident.

## Rules for every release

- Set `version` in the main `package.json` to the version of the release. The installer refuses a release older than itself, and the build stops if the numbers differ. Push the tag as soon as this change is on main, because until the release is out, `npx github:CoderHelm/harbor` refuses the one before it.
- Push one tag, and wait for its release before the next. GitHub runs one release at a time, and one that isn't newer than what is out doesn't get published.
- Never take a release back. If something is wrong with it, publish a newer one. Harbor remembers the newest release it has seen and doesn't use an older one.
