> **Note:** This project is no longer actively developed. The code and releases stay available.

# losable

[![CI](https://github.com/z00mggwp/losable/actions/workflows/ci.yml/badge.svg)](https://github.com/z00mggwp/losable/actions/workflows/ci.yml)

You update a container and its data is gone. The path in the compose file had a typo, or the app also wrote to a folder that nobody gave a volume. Nothing warns you, because until then everything works.

losable looks at your containers **before** that and shows what would be lost.

```
shop-typo-1  mariadb:11
   170 MB  /var/lib/mysql
           in a volume without a name (96829cf8bbe4)
           You mounted /var/lib/mysqll, but the data is in /var/lib/mysql.
  save it  docker cp shop-typo-1:/var/lib/mysql .

shop-notes-1  alpine:3
   3.0 kB  /srv/notes/my drafts
           1 file in the container itself, newest just now
  save it  docker cp shop-notes-1:'/srv/notes/my drafts' .

shop-tools-1  alpine:3
      2 B  /srv
           1 file in the container itself, newest just now
           Software was installed in the running container. That is gone too.
  save it  docker cp shop-tools-1:/srv .

[two more]

5 of 7 containers would lose data when recreated, for example by an update.
Save it first. Then give the path a volume with a name in your compose file:

  services:
    typo:
      volumes:
        - data:/var/lib/mysql
  volumes:
    data:
```

## Install

Linux (x86-64 and ARM64), one file without dependencies, from the [latest release](https://github.com/z00mggwp/losable/releases/latest):

```sh
curl -L https://github.com/z00mggwp/losable/releases/latest/download/losable-linux-x86_64.tar.gz | tar xz losable
sudo ./losable
```

For ARM64 it is `losable-linux-aarch64.tar.gz`. Or with Rust: `cargo install --git https://github.com/z00mggwp/losable`

## Use

```
losable              look at all containers
losable NAME...      look at these
losable --all        also show caches, logs and temporary files
losable --json       for other programs
```

The exit code is 1 when there is something to lose, so a script can stop before an update:

```sh
losable && docker compose pull && docker compose up -d
```

It only reads. It changes no container, and nothing leaves your computer. It uses the socket of Docker, like the `docker` command, so it needs the same rights.

## What it finds

- **Files in the container itself.** They are deleted with the container, and every update makes a new container.
- **Volumes without a name.** Many images ask for a volume, and Docker makes one with a random name if you gave none. `docker compose up` still takes it along, but after `docker compose down` the next container starts with an empty one. The old one stays on the disk until somebody runs `docker volume prune`.
- **A volume next to the right place**, such as `/var/lib/mysqll`, or `/var/lib/postgresql/data` when the image writes to `/var/lib/postgresql`.
- **Software that was installed in a running container**, and containers that were started with `--rm`.

It leaves out temporary files, caches, logs, and settings in `/etc` that the image writes at every start. `--all` shows them.

## What it cannot know

- Whether a file matters to you. It may list something that the app creates again.
- What is only in memory, or what a database has not written yet.
- Whether your volumes have a backup.
- It adds up at most 5000 files per container and then says "up to".

## Moving data into a volume

1. Stop the container: `docker compose stop shop`
2. Copy the data out with the `docker cp` line that losable shows.
3. Give the path a volume in the compose file and run `docker compose up -d`.
4. Stop it again, copy the data back with `docker cp`, start it. Check that the files belong to the right user.

For a database, make a dump with its own tool instead (`pg_dump`, `mysqldump`).

## How it is tested

On every change, GitHub starts PostgreSQL, MariaDB, nginx and other containers, some with their volumes right and some wrong. losable says what will be lost. Then all of them are really recreated, and the test looks file by file whether it was right ([tests/real.py](tests/real.py)).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). [MIT](LICENSE)
