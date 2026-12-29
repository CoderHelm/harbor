---
menu: When the install stops
description: Find the message AWS shows, mend the cause and install again.
order: 2
also: rollback failed create_failed rollback_complete error cloudformation stack troubleshooting quota limit free plan
---

# When the install stops

Find what stopped it, mend that, delete the empty stack and launch again. Nothing of value is lost: an install that did not finish holds no data.

1. Open the stack in [CloudFormation](https://console.aws.amazon.com/cloudformation/home), in the region you chose.
2. Open **Events** and find the oldest line with **CREATE_FAILED**. Its **Status reason** is the cause. The lines after it that say `Resource creation cancelled` only follow from it.
3. Look the message up below.
4. Delete the stack. AWS does not let you try again in one that says **ROLLBACK_COMPLETE**.
5. Open [Install Harbor on AWS](https://harborforclubs.com/install/) and launch again.

From a terminal, `npx -y github:CoderHelm/harbor status` prints the same reason, and `uninstall` deletes the empty stack.

## Your AWS account

| AWS says | What to do |
| --- | --- |
| `To use Aurora clusters with free plan accounts you need to set WithExpressConfiguration` | The account is on the AWS Free plan, which [allows only a small kind of database](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-free-tier.html). [Change it to the paid plan](https://docs.aws.amazon.com/awsaccountbilling/latest/aboutv2/free-tier-plans.html). Credits you have left still count |
| `Your account must be verified before you can add new CloudFront resources` | AWS does this with some new accounts. Open a case with [AWS Support](https://console.aws.amazon.com/support/home) under **Account and billing**, which is free, and paste the whole message. It can take some days |
| `The maximum number of VPCs has been reached` | A region holds 5 networks unless you ask for more, and Harbor makes one. Delete one that nothing uses, or ask for more in [Service Quotas](https://console.aws.amazon.com/servicequotas/home/services/vpc/quotas). Or choose another region |
| `Verify that you have permission to create service linked role` | The first database in an account needs a role that AWS makes by itself, and it was not there in time. Wait some minutes and launch again |
| `is not authorized to perform` | You are not an administrator of this account, or your organization forbids this service or region. Ask whoever runs the account |
| `Requires capabilities : [CAPABILITY_NAMED_IAM]` | The box about IAM at the end of the page was not ticked |

## Your own address

| What you see | What to do |
| --- | --- |
| `HostedZone works only in us-east-1` | Launch in `us-east-1`. Or make a certificate there yourself, choose **A domain somewhere else**, and keep your region |
| `No hosted zone found with ID` | The zone is in another AWS account, or the id has a typing mistake. Copy it from **Hosted zones** in the account you install in |
| `is not permitted in zone` | The address does not end in the name of the zone. A zone for `example.com` takes `harbor.example.com` |
| `but it already exists` | There is a record for this address already. Delete it in the zone, or choose another address |
| **Certificate** stays at **CREATE_IN_PROGRESS** for more than 30 minutes | The internet does not ask this zone about your domain. Compare the four name servers of the zone with those set where the domain was bought. They have to be the same. A private zone does not work |
| `doesn't cover the alternate domain name` | The certificate is for another name. Request one for exactly the address you typed |
| `The specified SSL certificate doesn't exist, isn't in us-east-1 region, isn't valid` | The certificate is in another region, or its status is not **Issued** yet |
| `One or more of the CNAMEs you provided are already associated with a different resource` | Another CloudFront distribution uses this address, perhaps in another account. Take it away there first |

## Harbor's own checks

| What you see | What to do |
| --- | --- |
| `is not the file this release was made with. Nothing was installed.` | The program that arrived is not the one the template names. Launch again. If it says so twice, [tell us privately](https://github.com/CoderHelm/harbor/security) |
| `harbor.zip could not be downloaded` | Your AWS account can't reach GitHub, or GitHub is down. Harbor keeps trying for ten minutes. Launch again, or [add the file yourself](#add-the-program-yourself) |
| `The bucket you tried to delete is not empty`, for **ReleaseBucket** | A file was added after the install stopped. Empty that bucket in S3, then delete the stack again |
| `The database changes did not apply` | Launch again. If it stops there twice, open an issue with the rest of the message |
| `already exists`, with a name that starts with `harbor-` | There is a Harbor with this name in the account. Give the new one another name |

## Add the program yourself

If your AWS account can't download from GitHub, you can put the file in place while the stack is being created. You have ten minutes from when **Release** starts.

1. Download `harbor.zip` of the version you are installing from the [releases](https://github.com/CoderHelm/harbor/releases).
2. Launch the stack. Under **Resources**, wait until **ReleaseBucket** is there and open it.
3. Create a folder named after the version, such as `v1.2.3`, and upload `harbor.zip` into it.

Harbor finds the file within a few seconds and checks it as if it had downloaded it. If the stack has already stopped, don't upload anything. Delete the stack and start again from step 2.

## Before you start

- The account is on the paid plan, and you sign in as an administrator.
- The region has room for one more network.
- For a domain in Route 53, the zone is public and in the same account.
- For a domain somewhere else, the certificate is in `us-east-1` and says **Issued**.

If your message is not here, [open an issue](https://github.com/CoderHelm/harbor/issues) with it. Leave out your account number and your address.
