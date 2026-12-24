"""Sends the emails Harbor left as files. It has no way to the database, and can send only from this server's own address."""
import json
import os

import boto3

s3 = boto3.client("s3")
ses = boto3.client("sesv2")


def send(key):
    try:
        mail = json.loads(s3.get_object(Bucket=os.environ["FILES"], Key=key)["Body"].read())
    except s3.exceptions.NoSuchKey:
        return  # sent before, and this is a second notice of it
    part = lambda text: {"Data": text, "Charset": "UTF-8"}
    try:
        ses.send_email(
            FromEmailAddress=os.environ["FROM"], Destination={"ToAddresses": [mail["to"]]},
            Content={"Simple": {"Subject": part(mail["subject"]), "Body": {"Text": part(mail["text"])}}},
        )
    except ses.exceptions.BadRequestException as error:
        # An address SES will never accept. Trying again would not help.
        print(json.dumps({"level": "WARN", "message": "SES refused an email", "why": error.response["Error"]["Code"]}))
    s3.delete_object(Bucket=os.environ["FILES"], Key=key)


def handler(event, _context):
    for message in event.get("Records", []):
        for record in json.loads(message["body"]).get("Records", []):
            send(record["s3"]["object"]["key"])
