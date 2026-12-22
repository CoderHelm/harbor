# PostgreSQL that takes the time from a shared file.
FROM postgres:16 AS build
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends gcc libc6-dev
COPY shift.c /
RUN gcc -O2 -Wall -Wextra -Werror -shared -fPIC -o /shift.so /shift.c
FROM postgres:16
COPY --from=build /shift.so /shift.so
COPY --chmod=755 start.sh /start.sh
USER postgres
ENTRYPOINT ["/start.sh"]
