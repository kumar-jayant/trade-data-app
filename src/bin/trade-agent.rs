fn main(){
    let args:Vec<String>=std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(),"help"|"--help"|"-h"){
        println!("{}",trade_data_app::agent::HELP);
        return
    }
    match trade_data_app::agent::run(&args){
        Ok(result)=>println!("{result}"),
        Err(err)=>{
            let message=err.downcast_ref::<trade_data_app::agent::Message>().map(|e|e.0)
                .unwrap_or("Request rejected. Check input, job and desktop version.");
            println!("{}",serde_json::json!({"error":message}));
            std::process::exit(1);
        }
    }
}
