# The roles GitHub deploys with

`template.yaml` makes one role in AWS for each environment on GitHub: `website`, `demo`, `hosted` and `releases`. GitHub proves which environment a job runs in, and AWS gives it that one role for an hour or two. No key is stored anywhere. What each role can do, and how a deploy goes, is in [Deploying from GitHub](../../docs/running/from-github.md).

An administrator of the account applies this by hand, once, and again when it changes. GitHub cannot: the roles may not touch themselves.

`template.yaml` is written from `infra/lib/deploys.mjs`. Change that, then run `node infra/deploys/build.mjs`.

## 1. Look up what is there

Everything is in `us-east-1`. Skip what you do not have.

```sh
export AWS_REGION=us-east-1
# Does the account know GitHub already? An account can hold only one provider for it.
aws iam list-open-id-connect-providers
# How GitHub names your repository.
gh api repos/<owner>/<repository>/actions/oidc/customization/sub --jq .sub_claim_prefix
# The website's distribution.
aws cloudformation describe-stacks --stack-name harbor-site --query "Stacks[0].Outputs[?OutputKey=='Distribution'].OutputValue" --output text
# The website's policy for headers.
aws cloudformation describe-stack-resource --stack-name harbor-site --logical-resource-id Headers --query StackResourceDetail.PhysicalResourceId --output text
# For a demo or a hosted Harbor that runs already: its gateway, and the secret with the database's password.
aws cloudformation describe-stack-resource --stack-name harbor-demo --logical-resource-id Gateway --query StackResourceDetail.PhysicalResourceId --output text
aws rds describe-db-clusters --db-cluster-identifier harbor-demo --query "DBClusters[0].MasterUserSecret.SecretArn" --output text
```

## 2. Apply it

```sh
aws cloudformation deploy --stack-name harbor-deploys --template-file infra/deploys/template.yaml \
  --capabilities CAPABILITY_NAMED_IAM --parameter-overrides \
  SiteDistribution=<id> SiteHeaders=<id> Zone=<zone id> \
  DemoHost=demo.example.com DemoGateway=<id> DemoSecret=<arn> \
  HostedHost=app.example.com Making=hosted
aws cloudformation describe-stacks --stack-name harbor-deploys --query "Stacks[0].Outputs" --output table
```

- Add `MakeProvider=yes` only if the list in step 1 has no `token.actions.githubusercontent.com`. If the one you have does not name `sts.amazonaws.com` as an audience, add that to it.
- Add `Owner=` and `Repository=` when this is not `CoderHelm/harbor`. They are the two halves of what GitHub printed after `repo:`, with the numbers.
- Leave out the host of anything you do not run, and there are no roles for it.
- Add `Releases=yes` when you publish releases of your own. The bucket for them comes from [infra/releases](../releases/README.md).
- `Making` names a stack that is not there yet: `demo`, `hosted` or `none`. See step 5.

## 3. Hand over a demo that runs already

Its roles have to carry the new limit before the service role may touch them. Do that once with your own sign-in, and with the value of `DemoBoundary` from the outputs. It needs another version than the one that runs.

```sh
node infra/deploy-demo.mjs --host demo.example.com --dist dist --boundary <DemoBoundary>
```

The demo then no longer has a role for updating itself. The old one and its limit are left over, under the path `/harbor-update/demo/` in IAM. Delete both.

## 4. Tell GitHub

Make the environments, let only `main` use them, and put the values in as secrets of the environment. GitHub then leaves them out of its logs.

```sh
R=<owner>/<repository>
for E in website demo hosted; do
  gh api -X PUT "repos/$R/environments/$E" -F "deployment_branch_policy[protected_branches]=false" -F "deployment_branch_policy[custom_branch_policies]=true"
  gh api "repos/$R/environments/$E/deployment-branch-policies" -f name=main
done
gh secret set AWS_ROLE --repo "$R" --env website   # it asks for the value
```

| Secret | website | demo | hosted | What it is |
| --- | --- | --- | --- | --- |
| `AWS_ROLE` | yes | yes | yes | `WebsiteRole`, `DemoRole`, `HostedRole` from the outputs |
| `HARBOR_SERVICE_ROLE` | | yes | yes | `DemoServiceRole`, `HostedServiceRole` |
| `HARBOR_BOUNDARY` | | yes | yes | `DemoBoundary`, `HostedBoundary` |
| `HARBOR_HOST` | | yes | yes | the address, without `https://` |
| `HARBOR_ZONE` | | yes | to make it | the id of the zone |
| `HARBOR_EMAIL` | | to make it | to make it | who gets alarms, and is the first admin of a hosted Harbor |
| `HARBOR_CERTIFICATE` | | if you gave one | | the ARN of your own certificate for the demo |

The environment `releases` is for tags and not for `main`. How to make it is in [infra/releases](../releases/README.md).

Nothing deploys until you say what may. Name the ones that are ready:

```sh
gh variable set DEPLOYS --repo "$R" --body "website demo"
```

`main` has to be protected. Whoever can change `main` can deploy.

## 5. A stack that is not there yet

Before they exist, some things have no name to limit a role by: the list of staff, the certificate, the distribution, the gateway and the database's password. So the service role gets wider rights for the one stack `Making` names, and only while it does. In that time it could change a gateway of another product, or mark one of its certificates, lists of people or distributions as Harbor's and then change it.

0. For `hosted`, let Cognito send through SES. AWS makes one role for that in an account, and nothing in the stack may make roles. If it says that the name has been taken, it is there:

   ```sh
   aws iam create-service-linked-role --aws-service-name email.cognito-idp.amazonaws.com
   ```

1. Apply with `Making=hosted`, set the secrets, and add `hosted` to `DEPLOYS`.
2. Run **Hosted** by hand on GitHub, with you watching. The demo has to run the newest release.
3. Look up the gateway and the secret as in step 1, for `harbor-hosted`.
4. Apply again with `HostedGateway=`, `HostedSecret=` and `Making=none`.

The same goes for a later release that brings a new thing of that kind, or that replaces one. The deploy fails, AWS takes it back, and the release's notes say so.

## When something is not allowed

A deploy of the demo or the hosted Harbor first compares the roles in AWS with what the version needs, the list in `infra/lib/needs.mjs`. When it says that a right is missing or that the roles are older, apply this again with the same values: nothing has changed yet.

If AWS refuses something all the same, the run on GitHub says which part failed and leaves out the account. The whole message is in the stack's events in the CloudFormation console. If a right is missing there, add it in `infra/lib/deploys.mjs`, where a test asks for the narrowest form, and apply this again.
