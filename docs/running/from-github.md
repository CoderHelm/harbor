---
title: Deploying from GitHub
menu: Deploying from GitHub
description: For people who run Harbor for others. GitHub puts each release up by itself, with a role in AWS and no stored key.
order: 1
---

# Deploying from GitHub

A club that runs its own Harbor does not need this: Harbor [updates itself](../updating.md). This page is for people who run Harbor for others, or a public demo, from their own copy of the repository. GitHub then does every deploy, and nobody signs in to AWS for it.

## How a deploy works

| What | When | What goes up |
| --- | --- | --- |
| Website | CI is green on `main`, and the pages people see are not the ones it makes | `site/` and `docs/` |
| Demo | At 09:17 UTC, when `main` changed since the day before. Also after each release, and by hand | `main`, or the release |
| Template | A release is out | That release's template, under its version. A file there is never changed |
| Hosted | After the demo ran a release and a browser could visit it | That same release |

Only one deploy of each runs at a time, and none is stopped halfway. A deploy of the demo ends every copy that is open, which is why it waits for a quiet hour.

A deploy to the hosted Harbor goes like this:

1. The release's files are fetched, and their signature is checked against Harbor's own release workflow.
2. CI has to be green for the commit the release was made from.
3. The roles in AWS are compared with what the release needs. If a right is missing, the run names it and stops, and nothing has changed.
4. The change is prepared and refused if it would replace the database, the files or a list of people.
5. It is applied. If requests start to fail within ten minutes, AWS takes it back.
6. The address is asked for its version. If it does not answer with the new one within five minutes, the version before goes in again.

If step 5 or 6 takes the release back, the run is red. The demo does step 3 too. Going back never undoes a change to the database: such changes always work with the release before, and the older program leaves alone what it does not know.

## What GitHub can access

There is no AWS key on GitHub. A job proves with a signed note from GitHub which environment of which repository it runs in, and AWS gives it a role for an hour or two.

| Role | What it can do | What it cannot |
| --- | --- | --- |
| Website | Write the site's bucket, clear its cache, and change its stack: the bucket, the distribution, its function and its headers | Anything else |
| Demo, Hosted | Start CloudFormation on its one stack, always with the service role | Delete the stack, look into it, use another role |
| Releases | Write a new file to the bucket of templates, and say which release is the newest | Change or delete a file of an earlier release, or change the bucket |
| Service role | Make and change what a Harbor stack holds, by name, by tag or by exact id | Reach another product, people in IAM, billing, the organisation or these roles |
| Roles inside the stack | What Harbor needs to run | Go past the limit every one of them carries, or change the stack |

The job that builds has no role. The job that has the role runs only scripts of this repository without other people's packages.

The repository is public, and so is every log. Account numbers, ARNs, zones, addresses inside AWS and email addresses are left out of what the scripts print, also when AWS puts them in an error. The whole error is in the CloudFormation console.

## Set up the roles

An administrator of the AWS account applies one template, makes an environment on GitHub for each of them and fills in their secrets. Each step with its command is in [infra/deploys](https://github.com/CoderHelm/harbor/blob/main/infra/deploys/README.md).

A Harbor made this way has `RolesBoundary` filled in. It has no role to update itself with, and **Settings**, **Updates** does not offer to.

## Manual steps

- A change to the roles themselves, before the deploy that needs it. The first deploy of the website that changes its headers is red until the role with `SiteHeaders` is in place.
- A first deploy, and a release that adds or replaces something AWS names by an id, such as the gateway. For that time the service role gets wider rights, and an administrator takes them away again.
- A change to the website's certificate, its DNS records or its origin access control. The role may read some of these and change none, so an administrator updates the stack.
- A red run. Look at it before you start the next one.

## Start a deploy by hand

Website, demo and hosted can be started on GitHub under **Actions**. For the demo you choose between `main` and the newest release. If the hosted Harbor did not get a release because the demo moved on to `main` in between, run the demo with the release again.
