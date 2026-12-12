use super::*;

pub fn approve(
    call: &mut Call,
    home: Option<String>,
    path: Option<String>,
) -> Result<Output, Error> {
    let selected = Bundle::resolve(call)?;
    let state = selected.load()?;
    if !state.supervised() {
        return lifecycle::approve_plan(call);
    }
    let dir = selected
        .dir()
        .canonicalize()
        .map_err(Error::task_internal)?;
    let bundle = Bundle::at(dir.clone());
    let mut exact = Call {
        bundle: Some(&dir),
        cwd: call.cwd,
        warn: call.warn,
    };
    let root = registry(home)?;
    let file = root.join(identity(&dir)).with_extension("json");
    let launched = supervised::execution(&state)?.launch;
    if !launched && !file.try_exists().map_err(Error::task_internal)? {
        return lifecycle::approve_plan(&mut exact);
    }
    let repo = repo_root(&dir)?
        .canonicalize()
        .map_err(Error::task_internal)?;
    if dir.parent() != Some(&repo.join(".agent-work"))
        || !dir
            .file_name()
            .is_some_and(|p| p.to_string_lossy().starts_with("ai-task--"))
    {
        return Err(Error::TaskUsage("invalid runner bundle".into()));
    }
    fs::create_dir_all(&root).map_err(Error::task_internal)?;
    let _guard = lock(&root.join(identity(&repo)).with_extension("lock"))?;
    let previous = if file.try_exists().map_err(Error::task_internal)? {
        Some(read(&file)?)
    } else {
        None
    };
    let calls = previous.as_ref().map_or(0, |data| data.calls);
    lifecycle::approve_plan_with_calls(&mut exact, calls, |next| {
        if next.version != state.version {
            return Err(Error::TaskIllegalTransition(
                "task changed during approval".into(),
            ));
        }
        let approved = contract(&repo, &bundle, next)?;
        if !launched {
            if let Some(mut data) = previous {
                data.reconcile(&bundle, next, approved, true)?;
            }
            return Ok(());
        }
        let data = if let Some(mut data) = previous {
            let plan = approved.plan.clone();
            let mut candidate = read(&file)?;
            candidate.reconcile(&bundle, next, approved, true)?;
            data.renewal = Some(plan);
            data.recover = true;
            data
        } else {
            Record::new(approved, next, path.unwrap_or_default())?
        };
        write_beside(
            &file,
            &serde_json::to_vec_pretty(&data).map_err(Error::task_internal)?,
        )
    })
}
